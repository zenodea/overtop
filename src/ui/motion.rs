//! Everything that moves. All motion eases towards real values and never invents any.
use super::{view::View, world::*, *};
use std::collections::HashMap;

/// The light behind the cursor. There is only ever one: new moves extend its path, so it
/// flies on and grows instead of starting over.
#[derive(Default)]
pub(super) struct Comet {
    path: Vec<String>, // rows in the order the cursor passed them
    head: f64,         // how far along the path the light is
    tail: f64,         // and where it ends
    pub light: HashMap<String, f64>,
    last: f64,
}

impl Comet {
    pub fn extend(&mut self, rows: &[String]) {
        for row in rows {
            if let Some(i) = self.path.iter().position(|r| r == row) {
                self.path.remove(i);
                self.head -= f64::from(u8::from((i as f64) < self.head));
                self.tail -= f64::from(u8::from((i as f64) < self.tail));
            }
            self.path.push(row.clone());
        }
        self.tail = self.tail.max(0.);
        self.head = self.head.max(self.tail);
    }
    pub fn fly(&mut self, now: f64) {
        let dt = (now - self.last).min(0.05);
        self.last = now;
        let near = |secs: f64| 1. - (-dt / secs).exp();
        let end = self.path.len() as f64;
        self.head += (end - self.head) * near(0.045);
        self.tail += (end - self.tail) * near(0.2);
        // Light lingers a moment, so turning around melts one tail into the other.
        for v in self.light.values_mut() {
            *v *= 1. - near(0.07);
        }
        let long = self.head - self.tail;
        if end - self.tail < 0.05 {
            (self.head, self.tail) = (0., 0.);
            self.path.clear();
        }
        let power = (0.4 + 0.6 * (long / 14.).min(1.).sqrt()) * long.clamp(0., 1.);
        for (i, row) in self.path.iter().enumerate() {
            let (from, to) = (i as f64, (i + 1) as f64);
            let reached = (self.head - from).clamp(0., 1.);
            let near = ((to - self.tail) / long.max(0.01)).clamp(0., 1.);
            let v = self.light.entry(row.clone()).or_default();
            *v = v.max(power * reached * near.powf(1.5));
        }
        self.light.retain(|_, v| *v > 0.01);
        let gone = (self.tail as usize).min(self.path.len());
        self.path.drain(..gone);
        (self.head, self.tail) = (self.head - gone as f64, self.tail - gone as f64);
    }
}

pub(super) struct Tween {
    from: f64,
    pub to: f64,
    start: f64,
    secs: f64,
    pub seen: bool,
}

impl Tween {
    fn at(&self, now: f64) -> f64 {
        let t = ((now - self.start) / self.secs).clamp(0., 1.);
        self.from + (self.to - self.from) * t * t * (3. - 2. * t)
    }
}

impl View {
    /// Ease a value towards its target. Keyed by meaning, never by screen row.
    pub fn tween(&self, key: &str, to: f64, secs: f64, from: f64) -> f64 {
        let mut all = self.tweens.borrow_mut();
        let t = all.entry(key.into()).or_insert(Tween {
            from,
            to,
            start: self.tick,
            secs,
            seen: true,
        });
        t.seen = true;
        if t.to != to {
            (t.from, t.start, t.secs) = (t.at(self.tick), self.tick, secs);
            t.to = to;
        }
        if self.tick - t.start < t.secs && t.from != t.to {
            self.moving.set(true);
        }
        t.at(self.tick)
    }

    /// 1 the moment something appears, 0 once it has settled.
    pub fn flash(&self, born: f64) -> f64 {
        const FLASH: f64 = 1.4;
        if self.shown.is_some() {
            return 0.; // nothing is new in a moment that stands still
        }
        let t = 1. - (self.now - born) / FLASH;
        if t > 0. {
            self.moving.set(true);
        }
        t.clamp(0., 1.)
    }

    pub fn pulse(&self) -> f64 {
        0.5 + 0.5 * (self.tick * std::f64::consts::TAU / 2.).sin()
    }

    /// The scale moves in doublings: up quickly, down slowly and only after a pause.
    pub fn peak(&self, key: &str, series: &Series, secs: f64) -> f64 {
        let from = self.now - secs - 5.;
        let top = series
            .iter()
            .filter(|v| v.0 >= from)
            .map(|v| v.1)
            .fold(1024., f64::max);
        let to = 2f64.powf(top.log2().ceil());
        let up = self.tweens.borrow().get(key).is_none_or(|t| to >= t.to);
        self.tween(key, to, if up { 1.2 } else { 6. }, to)
    }

    pub fn bar(
        &self,
        b: &mut Canvas,
        (x, y, n): (usize, usize, usize),
        key: &str,
        part: f64,
        color: Color,
    ) {
        const TIP: [&str; 8] = ["", "▏", "▎", "▍", "▌", "▋", "▊", "▉"];
        let p = palette();
        let eighths =
            (self.tween(key, part.clamp(0., 1.), 0.45, 0.) * n as f64 * 8.).round() as usize;
        let lit = eighths.div_ceil(8);
        b.put(x + lit, y, &"·".repeat(n - lit), p.faint);
        for i in 0..lit {
            let glyph = if i < eighths / 8 {
                "█"
            } else {
                TIP[eighths % 8]
            };
            let t = if lit > 1 {
                i as f64 / (lit - 1) as f64
            } else {
                1.
            };
            b.put(x + i, y, glyph, mix(p.bg, color, 0.45 + 0.55 * t));
        }
    }

    /// A wave of dots. The newest reading is pinned to the right edge and every column is
    /// read afresh each frame, so slopes keep flowing between readings. `lift` raises small values.
    #[allow(clippy::too_many_arguments)]
    pub fn wave(
        &self,
        b: &mut Canvas,
        (x, y, w, h): (usize, usize, usize, usize),
        series: &Series,
        secs: f64,
        max: f64,
        color: &dyn Fn(f64) -> Color,
        flip: bool,
        lift: bool,
    ) {
        let dt = secs / (2 * w) as f64;
        let edge = self.now - self.lag(series);
        let at = |i: usize| {
            let t = edge - (2 * w - 1 - i) as f64 * dt;
            if lift {
                // Small graphs: round each reading into a hill.
                const HILL: [(f64, f64); 5] =
                    [(-0.5, 1.), (-0.25, 2.), (0., 3.), (0.25, 2.), (0.5, 1.)];
                // Nothing sent or read is a thin line, only the time before is blank.
                return HILL
                    .iter()
                    .filter_map(|(o, k)| Some(k * value(series, t + o)?.max(1e-3)))
                    .sum::<f64>()
                    / 9.;
            }
            // Keep the crest when several readings share one column.
            [-0.5, -0.25, 0., 0.25, 0.5]
                .iter()
                .filter_map(|o| value(series, t + o * dt))
                .fold(0., f64::max)
        };
        self.paint(b, (x, y, w, h), at, max, color, flip, lift);
    }

    /// The dots themselves: two readings per column, four levels per row.
    #[allow(clippy::too_many_arguments)]
    pub fn paint(
        &self,
        b: &mut Canvas,
        (x, y, w, h): (usize, usize, usize, usize),
        at: impl Fn(usize) -> f64,
        max: f64,
        color: &dyn Fn(f64) -> Color,
        flip: bool,
        lift: bool,
    ) {
        const UP: [[u32; 5]; 2] = [[0, 64, 68, 70, 71], [0, 128, 160, 176, 184]];
        const DOWN: [[u32; 5]; 2] = [[0, 1, 3, 7, 71], [0, 8, 24, 56, 184]];
        if w == 0 || h == 0 {
            return;
        }
        let set = if flip { DOWN } else { UP };
        let dots = |v: f64| {
            let part = (v / max.max(f64::EPSILON)).clamp(0., 1.);
            let part = if lift { part * (2. - part) } else { part };
            (part * (4 * h) as f64).ceil() as usize
        };
        let shades: Vec<f64> = (1..=h).map(|r| 0.45 + 0.55 * r as f64 / h as f64).collect();
        for col in 0..w {
            let (l, r) = (at(2 * col), at(2 * col + 1));
            let (tone, l, r) = (color(l.max(r)), dots(l), dots(r));
            for (row, shade) in shades.iter().enumerate() {
                let part = |n: usize| n.saturating_sub(4 * row).min(4);
                let m = set[0][part(l)] | set[1][part(r)];
                if m == 0 {
                    break;
                }
                let yy = if flip { y + row } else { y + h - 1 - row };
                b.put(
                    x + col,
                    yy,
                    char::from_u32(0x2800 + m).unwrap().encode_utf8(&mut [0; 4]),
                    mix(palette().bg, tone, *shade),
                );
            }
        }
    }

    pub fn trend(
        &self,
        b: &mut Canvas,
        (x, y, n): (usize, usize, usize),
        series: &Series,
        floor: f64,
        color: Color,
    ) {
        let p = palette();
        let dt = 3.;
        let edge = ((self.now - self.lag(series)) / dt).floor() * dt;
        let vals: Vec<_> = (0..n)
            .map(|i| value(series, edge - (n - 1 - i) as f64 * dt).unwrap_or(0.))
            .collect();
        let max = vals.iter().copied().fold(floor, f64::max);
        for (i, v) in vals.into_iter().enumerate() {
            let k = (v / max * 8.).round() as usize;
            if k == 0 {
                b.put(x + i, y, "·", p.faint);
            } else {
                b.put(
                    x + i,
                    y,
                    ["▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"][k.min(8) - 1],
                    mix(p.bg, color, 0.45 + 0.07 * k as f64),
                );
            }
        }
    }
}
