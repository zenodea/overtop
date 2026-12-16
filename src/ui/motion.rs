//! Animate only the graph cells; labels and readings always show the actual sample.
use super::*;
use crate::terminal::width;

type Stat = (&'static str, String, Style);
pub(super) type Series = (
    &'static str,
    Style,
    fn(&Snapshot) -> Option<f64>,
    Option<f64>,
);

// Shared with the static overview so the meters always fit between the labels.
pub(super) fn stats(s: &Snapshot, w: usize) -> ([Stat; 5], usize) {
    let hw = &s.hardware;
    let stat = [
        ("CPU", pct(hw.cpu), Blue),
        (
            "RAM",
            format!("{}/{}", bytes(hw.ram_used), bytes(hw.ram_total)),
            Purple,
        ),
        ("GPU", pct(hw.gpu), Accent),
        ("↓", rate(total_net(s, false)), Blue),
        ("↑", rate(total_net(s, true)), Purple),
    ];
    let used = stat
        .iter()
        .map(|(k, v, _)| width(k) + width(v) + 1)
        .sum::<usize>();
    (stat, (w.saturating_sub(used + 4) / 4).max(1))
}

pub(super) fn charts() -> [Series; 5] {
    [
        ("CPU", Blue, |s| s.hardware.cpu, Some(100.)),
        (
            "RAM",
            Purple,
            |s| {
                let h = &s.hardware;
                (h.ram_total > 0).then(|| h.ram_used as f64 * 100. / h.ram_total as f64)
            },
            Some(100.),
        ),
        ("GPU", Accent, |s| s.hardware.gpu, Some(100.)),
        (
            "↓ RX",
            Blue,
            |s| total_net(s, false).map(|v| v as f64),
            None,
        ),
        (
            "↑ TX",
            Purple,
            |s| total_net(s, true).map(|v| v as f64),
            None,
        ),
    ]
}

fn blend(from: Option<f64>, to: f64, t: f64) -> f64 {
    from.map_or(to, |v| v + (to - v) * t)
}

// One extra sample supplies the left edge of the previous window. Interpolate
// screen heights, not rates, since an incoming or outgoing peak changes the scale.
fn slide(samples: &mut [Option<f64>], n: usize, fixed: Option<f64>, t: f64) -> String {
    if samples.len() < 2 || t >= 1. {
        return render::spark(samples, n, fixed);
    }
    let old = &samples[..samples.len() - 1];
    if t <= 0. {
        return render::spark(old, n, fixed);
    }
    let peak =
        |v: &[Option<f64>]| fixed.unwrap_or_else(|| v.iter().flatten().copied().fold(1., f64::max));
    let before = peak(old);
    let after = peak(&samples[samples.len().saturating_sub(n)..]);
    for i in (0..samples.len()).rev() {
        // Unknown readings stay blank and never pull a neighbor toward zero.
        let prev = i
            .checked_sub(1)
            .and_then(|j| samples[j])
            .map(|v| v / before);
        samples[i] = samples[i].map(|v| blend(prev, v / after, t));
    }
    render::spark(samples, n, Some(1.))
}

fn meter(c: &mut Canvas, x: usize, y: usize, n: usize, pct: f64, style: Style) {
    const EDGE: [&str; 8] = ["", "▏", "▎", "▍", "▌", "▋", "▊", "▉"];
    let eighths = (pct.clamp(0., 100.) * (n * 8) as f64 / 100.).round() as usize;
    let filled = eighths.div_ceil(8);
    let mut bar = "█".repeat(eighths / 8);
    bar.push_str(EDGE[eighths % 8]);
    c.put(x, y, &bar, style);
    let track = if style == Selected { Selected } else { Dim };
    c.put(x + filled, y, &"░".repeat(n - filled), track);
}

pub(super) fn paint(a: &App, c: &mut Canvas, w: usize, h: usize, progress: f64) {
    if w < 52 || h < 13 || a.mode != Mode::Live || a.dialog.is_some() {
        return;
    }
    let t = progress.clamp(0., 1.);
    let t = t * t * (3. - 2. * t);
    let s = &a.update.snapshot;
    let prev = a.frames.iter().rev().nth(1);
    if a.page == 0 {
        let (stat, gap) = stats(s, w);
        let n = gap.saturating_sub(3).min(14);
        if n >= 4 {
            let mut x = 2;
            for ((key, value, style), (_, _, metric, _)) in stat.iter().zip(charts()).take(3) {
                x += width(key) + width(value) + 1;
                if let Some(v) = metric(s) {
                    meter(c, x + 1, 3, n, blend(prev.and_then(metric), v, t), *style);
                }
                x += gap;
            }
        }
        if w >= 78 && h >= 19 {
            let x = (w * 48 / 100).max(38) + 1;
            let n = w - x - 21;
            let history = a.frames.iter().rev().filter(|f| f.at <= s.at).take(n + 1);
            let mut values = Vec::with_capacity(n + 1);
            for (i, (_, style, metric, max)) in charts().into_iter().enumerate() {
                values.clear();
                values.extend(history.clone().map(metric));
                values.reverse();
                c.put(x + 8, 5 + i, &slide(&mut values, n, max, t), style);
            }
        }
    } else if a.page == 4 && a.tab == 1 && a.query.is_empty() {
        // Match draw_table's centered viewport. Filtering breaks the 1:1 core index.
        let cores = &s.hardware.cores;
        let rows = h - 10;
        let sel = a.index.min(cores.len().saturating_sub(1));
        let start = sel
            .saturating_sub(rows / 2)
            .min(cores.len().saturating_sub(rows));
        for (j, &v) in cores.iter().skip(start).take(rows).enumerate() {
            let i = j + start;
            let old = prev.and_then(|p| p.hardware.cores.get(i)).copied();
            let style = if i == sel { Selected } else { Blue };
            meter(c, 39, j + 7, (w - 42).min(25), blend(old, v, t), style);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn update(at: i64, load: f64) -> Update {
        Update {
            snapshot: Snapshot {
                at,
                hardware: Hardware {
                    cpu: Some(load),
                    cores: vec![load; 32],
                    ram_used: 3 << 30,
                    ram_total: 8 << 30,
                    ..Default::default()
                },
                ..Default::default()
            },
            persistent: false,
            events: vec![],
            cfg: Settings::default(),
        }
    }

    #[test]
    fn chart_rescales_without_filling_unknowns() {
        let at = |t| slide(&mut [Some(100.), Some(0.), Some(50.), None], 3, None, t);
        assert_eq!(at(0.), "█▁▅");
        assert_eq!(at(0.5), "▅▅ ");
        assert_eq!(at(1.), "▁█ ");
    }

    #[test]
    fn live_animation_settles_on_real_samples_and_preserves_readings() {
        let mut a = App::new(update(10, 0.));
        a.accept(update(11, 100.));
        for (w, h) in [(52, 13), (78, 19), (112, 30), (200, 60)] {
            let mut c = a.render(w, h);
            let base = c.plain();
            paint(&a, &mut c, w, h, 0.5);
            if w >= 78 {
                assert!(c.plain().lines().nth(5).unwrap().contains("▁▅"));
            }
            paint(&a, &mut c, w, h, 1.);
            let end = c.plain();
            let header = |text: &str| text.lines().nth(3).unwrap().chars().collect::<Vec<_>>();
            for (old, new) in header(&base).into_iter().zip(header(&end)) {
                assert!(old == ' ' || old == new);
            }
            assert!(base.lines().skip(4).eq(end.lines().skip(4)));
            if w >= 112 {
                assert!(end.lines().nth(3).unwrap().contains("CPU 100.0% ████"));
            }
        }
        a.change(4, 1);
        a.index = 31;
        let mut c = a.render(52, 13);
        paint(&a, &mut c, 52, 13, 0.5);
        assert!(
            c.plain()
                .lines()
                .nth(9)
                .unwrap()
                .contains("100.0%   █████░░░░░")
        );
        paint(&a, &mut c, 52, 13, 1.);
        assert!(
            c.plain()
                .lines()
                .nth(9)
                .unwrap()
                .contains("100.0%   ██████████")
        );
    }
}
