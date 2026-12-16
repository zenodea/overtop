//! Only the traces and meter fills move. All labels and readings are real sample values.
use super::*;
use crate::terminal::width;

pub(super) const WINDOW: usize = 32;

fn shade(tone: Style, level: usize) -> Style {
    let ramp = match tone {
        Blue => [25, 32, 75, 111, 153],
        Purple => [61, 98, 141, 177, 183],
        Accent => [30, 36, 44, 80, 122],
        Good => [28, 65, 71, 114, 156],
        Warn => [130, 172, 214, 221, 229],
        _ => return tone,
    };
    Ink(ramp[level])
}

pub(super) fn meter(c: &mut Canvas, x: usize, y: usize, n: usize, pct: f64, tone: Style) {
    const TIP: [&str; 8] = ["", "▏", "▎", "▍", "▌", "▋", "▊", "▉"];
    let units = (pct.clamp(0., 100.) * n as f64 * 0.08).round() as usize;
    let lit = units.div_ceil(8);
    for i in 0..lit {
        let glyph = if i < units / 8 { "█" } else { TIP[units % 8] };
        c.put(
            x + i,
            y,
            glyph,
            shade(tone, 4 - 4 * (lit - 1 - i) / (lit - 1).max(1)),
        );
    }
    let track = if tone == Selected { Selected } else { Ink(240) };
    c.put(x + lit, y, &"·".repeat(n - lit), track);
}

fn ease(t: f64) -> f64 {
    t * t * (3. - 2. * t)
}

// Dot heights, bottom up. Two columns of four dots share each braille character.
fn dots(left: usize, right: usize, base: usize) -> char {
    const L: [u32; 5] = [0, 64, 68, 70, 71];
    const R: [u32; 5] = [0, 128, 160, 176, 184];
    let mask = L[left.saturating_sub(base).min(4)] | R[right.saturating_sub(base).min(4)];
    if mask == 0 {
        ' '
    } else {
        char::from_u32(0x2800 + mask).unwrap()
    }
}

/// Move the sampling window horizontally, not just the heights of a row of bars.
/// Unknown data breaks the trace; an observed zero still has a baseline.
pub(super) fn wave(
    c: &mut Canvas,
    (x, y, w, h): (usize, usize, usize, usize),
    samples: &[Option<f64>],
    max: Option<f64>,
    tone: Style,
    progress: f64,
) {
    if w == 0 || h == 0 {
        return;
    }
    let window = WINDOW.min(w).max(2);
    let v = &samples[samples.len().saturating_sub(window + 1)..];
    let peak = |end: usize| {
        max.unwrap_or_else(|| {
            v[end.saturating_sub(window)..end]
                .iter()
                .flatten()
                .copied()
                .fold(1., f64::max)
        })
    };
    let last = v.len().saturating_sub(1);
    let t = if last == 0 { 1. } else { progress };
    let ceiling = (peak(last) * (1. - t) + peak(v.len()) * t).max(f64::EPSILON);
    let span = (window - 1) as f64 / (2 * w - 1) as f64;
    let height = |i: usize| {
        let pos = (last as f64 - (1. - t) - (2 * w - 1 - i) as f64 * span).max(-1.);
        if pos < -0.00001 {
            return 0;
        }
        let idx = pos as usize;
        let a = v.get(idx).copied().flatten();
        let b = v.get(idx + 1).copied().flatten();
        let f = pos.fract();
        let sample = match (a, b) {
            (Some(l), Some(r)) => l + (r - l) * ease(f),
            (Some(l), _) if f < 0.5 => l,
            (_, Some(r)) if f >= 0.5 => r,
            _ => return 0,
        };
        let ratio = (sample / ceiling).clamp(0., 1.);
        1 + (ratio * (4 * h - 2) as f64).round() as usize
    };
    let heights: Vec<_> = (0..w).map(|i| (height(2 * i), height(2 * i + 1))).collect();
    let mut line = String::with_capacity(3 * w);
    for row in 0..h {
        line.clear();
        line.extend(heights.iter().map(|&(l, r)| dots(l, r, 4 * row)));
        c.put(
            x,
            y + h - row - 1,
            &line,
            shade(tone, if h == 1 { 3 } else { 1 + 3 * row / (h - 1) }),
        );
    }
}

fn ram(s: &Snapshot) -> Option<f64> {
    let h = &s.hardware;
    (h.ram_total > 0).then(|| h.ram_used as f64 * 100. / h.ram_total as f64)
}

type Metric = fn(&Snapshot) -> Option<f64>;
const METRICS: [(&str, Style, Metric); 5] = [
    ("CPU", Blue, |s| s.hardware.cpu),
    ("RAM", Purple, ram),
    ("GPU", Accent, |s| s.hardware.gpu),
    ("↓ RX", Blue, |s| total_net(s, false).map(|v| v as f64)),
    ("↑ TX", Purple, |s| total_net(s, true).map(|v| v as f64)),
];

// Reserve the widest formatted reading, including its unit, before sharing spare space.
fn stats(a: &App, c: &mut Canvas, w: usize, t: f64) {
    let s = &a.update.snapshot;
    let full = w >= 60;
    let sizes = [10, if full { 15 } else { 10 }, 10, 9, 9];
    let mut x = if w >= 61 { 2 } else { 0 };
    let spare = w - x * 2 - sizes.iter().sum::<usize>();
    let bar = if spare >= 23 { (spare - 11) / 3 } else { 0 };
    let gap = (spare - bar * 3) / 4;
    let prev = a.frames.iter().rev().nth(1);
    for (i, (key, tone, metric)) in METRICS.into_iter().enumerate() {
        let key = if i == 3 {
            "↓"
        } else if i == 4 {
            "↑"
        } else {
            key
        };
        let value = metric(s);
        if t >= 1. {
            let display = match i {
                1 if full && value.is_some() => format!(
                    "{}/{}",
                    bytes(s.hardware.ram_used),
                    bytes(s.hardware.ram_total)
                ),
                3 | 4 => rate(total_net(s, i == 4)),
                _ => pct(value),
            };
            c.put(x, 3, key, Dim);
            c.put(x + sizes[i] - width(&display), 3, &display, tone);
        }
        x += sizes[i];
        if i < 3 {
            if let Some(v) = value
                && bar > 0
            {
                let old = prev.and_then(metric).unwrap_or(v);
                meter(c, x + 1, 3, bar, old + (v - old) * t, tone);
            }
            x += bar;
        }
        x += gap;
    }
}

// The activity panel spans both the privacy and recent-event panels on wide terminals.
pub(super) fn panels(w: usize, h: usize) -> (usize, usize) {
    let left = if w >= 78 { (w * 45 / 100).max(38) } else { w };
    let rows = if h < 24 {
        (h - 12).min(9)
    } else if left == w {
        (h / 2).min(15)
    } else {
        (h / 2).min(24)
    };
    (left, rows)
}

pub(super) fn overview(a: &App, c: &mut Canvas, w: usize, h: usize, t: f64) {
    stats(a, c, w, t);
    if h < 19 {
        return;
    }
    let (left, rows) = panels(w, h);
    let (x, y, height) = if left < w {
        (left + 1, 4, rows)
    } else if h >= 39 {
        (0, 4 + rows, 12)
    } else {
        return;
    };
    let s = &a.update.snapshot;
    let mut frames: Vec<_> = a.history().take(WINDOW + 1).collect();
    frames.reverse();
    let n = w - x;
    if t >= 1. {
        let title = if n >= 58 {
            format!("ACTIVITY  /  {:02} samples", frames.len().min(WINDOW))
        } else {
            "ACTIVITY".into()
        };
        render::frame(c, x, y, n, height, &title);
        let totals = format!(
            " {} tasks · {} sockets ",
            s.processes.len(),
            s.connections.len()
        );
        if width(&totals) + width(&title) + 8 <= n {
            c.put(w - 2 - width(&totals), y, &totals, Dim);
        }
        let findings = a
            .update
            .events
            .iter()
            .filter(|e| e.kind == "detection" && !a.dismissed.contains(e))
            .count();
        let info = format!(
            " Up {} · {findings} finding{} ",
            age(s.hardware.uptime as i64),
            if findings == 1 { "" } else { "s" }
        );
        render::line(c, x + 2, y + height - 1, n - 4, &info, Dim);
    }
    let mut samples = Vec::with_capacity(frames.len());
    for (i, (label, tone, metric)) in METRICS.into_iter().enumerate() {
        let top = y + 1 + i * (height - 2) / 5;
        let lines = y + 1 + (i + 1) * (height - 2) / 5 - top;
        samples.clear();
        samples.extend(frames.iter().map(|f| metric(f)));
        let display = |v| {
            if i < 3 {
                pct(v)
            } else {
                rate(v.map(|v| v as u64))
            }
        };
        let graph_width = n - 18;
        let recent = &samples[samples.len().saturating_sub(WINDOW.min(graph_width))..];
        if t >= 1. {
            let val = display(metric(s));
            let row = top + lines.saturating_sub(2) / 2;
            c.put(x + 2, row, label, tone);
            c.put(x + 14 - width(&val), row, &val, Bold);
            if lines > 1
                && let Some(peak) = recent.iter().flatten().copied().reduce(f64::max)
            {
                let peak = display(Some(peak));
                c.put(x + 2, row + 1, "peak", Dim);
                c.put(x + 14 - width(&peak), row + 1, &peak, Dim);
            }
        }
        wave(
            c,
            (x + 16, top, graph_width, lines),
            &samples,
            (i == 1).then_some(100.),
            tone,
            t,
        );
    }
}

pub(super) fn paint(a: &App, c: &mut Canvas, w: usize, h: usize, progress: f64) {
    if w < 52 || h < 13 || a.mode != Mode::Live || a.dialog.is_some() {
        return;
    }
    let t = ease(progress.clamp(0., 1.));
    if a.page == 0 {
        overview(a, c, w, h, t);
    } else if a.page == 4 {
        dashboard::paint(a, c, w, 5, h - 2, t);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dot_heights_and_gaps() {
        assert_eq!(dots(1, 0, 0), '⡀');
        assert_eq!(dots(4, 4, 0), '⣿');
        assert_eq!(dots(0, 0, 0), ' ');
        let mut c = Canvas::new(12, 4);
        let mut v = [Some(0.); 12];
        v[5] = Some(100.);
        v[8] = None;
        wave(&mut c, (0, 0, 12, 4), &v, Some(100.), Blue, 1.);
        let plain = c.plain();
        assert!(!plain.lines().next().unwrap().trim().is_empty());
        assert!(plain.lines().last().unwrap().contains(' '));
        wave(&mut c, (0, 0, 12, 4), &[None; 12], None, Blue, 1.);
        assert!(c.plain().trim().is_empty());
    }

    #[test]
    fn stats_dont_shift_with_digit_or_unit_changes() {
        let mut a = App::new(Update {
            snapshot: Snapshot::default(),
            persistent: false,
            events: vec![],
            cfg: Settings::default(),
        });
        for w in 52..=180 {
            let mut c = Canvas::new(w, 4);
            let mut positions = vec![];
            for v in [None, Some(0.), Some(9.9), Some(100.)] {
                let h = &mut a.update.snapshot.hardware;
                h.cpu = v;
                h.gpu = v;
                h.ram_total = 128 << 30;
                h.ram_used = (v.unwrap_or(0.) * (1u64 << 30) as f64) as u64;
                a.update.snapshot.interfaces = vec![Interface {
                    rx_bps: v.map(|x| x as u64 * 1024),
                    ..Default::default()
                }];
                stats(&a, &mut c, w, 1.);
                let line = c.plain();
                let x: Vec<_> = ["CPU", "RAM", "GPU", "↓", "↑"]
                    .iter()
                    .map(|k| width(line.split_once(k).unwrap().0))
                    .collect();
                if !positions.is_empty() {
                    assert_eq!(x, positions, "width {w}");
                }
                positions = x;
                c = Canvas::new(w, 4);
            }
        }
    }
}
