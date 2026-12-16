//! Resource views share the inspector's row order. Only the gauges repaint between samples.
use super::render::{chart, frame, line};
use super::*;
use crate::terminal::width;

fn readout(
    c: &mut Canvas,
    (x, y, w): (usize, usize, usize),
    label: &str,
    value: &str,
    active: bool,
    tone: Style,
) {
    if active {
        c.put(x, y, &" ".repeat(w), Selected);
        c.put(x + 1, y, "›", Selected);
    }
    let ink = |style| if active { Selected } else { style };
    let space = w - 5;
    let n = width(value).min(space - width(label).min(space / 2));
    line(c, x + 3, y, space - n, label, ink(tone));
    line(c, x + w - n - 1, y, n, value, ink(Normal));
}

fn start(sel: usize, count: usize, height: usize) -> usize {
    sel.saturating_sub(height / 2)
        .min(count.saturating_sub(height))
}

fn history(a: &App, metric: impl Fn(&Hardware) -> Option<f64>) -> Vec<Option<f64>> {
    let mut values: Vec<_> = a
        .history()
        .take(motion::WINDOW + 1)
        .map(|s| metric(&s.hardware))
        .collect();
    values.reverse();
    values
}

fn gauge(
    a: &App,
    c: &mut Canvas,
    (x, y, n): (usize, usize, usize),
    metric: impl Fn(&Hardware) -> Option<f64>,
    tone: Style,
    progress: f64,
) {
    if let Some(v) = metric(&a.update.snapshot.hardware) {
        let old = a
            .frames
            .iter()
            .rev()
            .nth(1)
            .and_then(|s| metric(&s.hardware))
            .unwrap_or(v);
        motion::meter(c, x, y, n, v + (old - v) * (1. - progress), tone);
    }
}

// Each of the first four pairs of hardware rows has a fixed, independently animated panel.
fn columns(a: &App, w: usize, h: usize) -> usize {
    let cols = if w >= 100 { 2 } else { 1 };
    if (a.page, a.tab) == (4, 0) && a.query.is_empty() && h >= 20 / cols + 5 {
        cols
    } else {
        0
    }
}

fn ratio(used: u64, total: u64) -> Option<f64> {
    (total != 0).then(|| 100. * used as f64 / total as f64)
}

fn cards(
    a: &App,
    c: &mut Canvas,
    t: Option<&Table>,
    (w, top, cols): (usize, usize, usize),
    progress: f64,
) {
    for (i, (title, tone)) in [
        ("CPU", Blue),
        ("RAM", Purple),
        ("GPU", Accent),
        ("DISK", Good),
    ]
    .into_iter()
    .enumerate()
    {
        let metric = |h: &Hardware| match i {
            0 => h.cpu,
            1 => ratio(h.ram_used, h.ram_total),
            2 => h.gpu,
            _ => ratio(h.disk_used?, h.disk_total?),
        };
        let x = (i % cols) * w / cols;
        let y = top + 5 * (i / cols);
        let n = (i % cols + 1) * w / cols - x;
        let trend = n / 3;
        if let Some(t) = t {
            frame(c, x, y, n, 5, title);
            if matches!(title, "RAM" | "DISK")
                && let Some(p) = metric(&a.update.snapshot.hardware)
            {
                let text = format!(" {p:.1}% ");
                c.put(x + n - text.len() - 2, y, &text, tone);
            }
            for j in [0, 1] {
                let k = i * 2 + j;
                let cells = &t.rows[k].cells;
                readout(
                    c,
                    (x + 1, y + 1 + j * 2, n - 2),
                    &cells[0],
                    &cells[1],
                    k == a.index,
                    tone,
                );
            }
        } else {
            gauge(a, c, (x + 3, y + 2, n - trend - 7), metric, tone, progress);
            motion::wave(
                c,
                (x + n - trend - 2, y + 2, trend, 1),
                &history(a, metric),
                Some(100.),
                tone,
                progress,
            );
        }
    }
}

fn cores(
    a: &App,
    c: &mut Canvas,
    t: Option<&Table>,
    (w, top, bottom): (usize, usize, usize),
    progress: f64,
) {
    let count = t.map_or_else(|| a.update.snapshot.hardware.cores.len(), |t| t.rows.len());
    if count == 0 {
        return;
    }
    let sel = a.index.min(count - 1);
    let extra = (bottom - top).saturating_sub(count + 3);
    let detail = if extra >= 5 { extra } else { 0 };
    let height = bottom - top - detail - 3;
    let first = start(sel, count, height);
    let trend = if w >= 76 { w / 3 } else { 0 };
    let bar = w - 24 - trend;
    let core = |i: usize| {
        t.and_then(|t| t.rows[i].cells[0].strip_prefix("CPU ")?.parse().ok())
            .unwrap_or(i)
    };
    if let Some(t) = t {
        frame(c, 0, top, w, height + 3, "CORES");
        c.put(4, top + 1, "CORE       NOW    UTILIZATION", Dim);
        if trend > 0 {
            c.put(w - trend, top + 1, "RECENT SAMPLES", Dim);
        }
        for (j, row) in t.rows.iter().skip(first).take(height).enumerate() {
            let i = first + j;
            let y = top + 2 + j;
            readout(
                c,
                (1, y, 20),
                &row.cells[0],
                &row.cells[1],
                i == sel,
                Accent,
            );
            if trend > 0 {
                let id = core(i);
                let text = chart(
                    a,
                    trend - 2,
                    |s| s.hardware.cores.get(id).copied(),
                    Some(100.),
                );
                c.put(w - trend, y, &text, if i == sel { Accent } else { Blue });
            }
        }
        if detail > 0 {
            let id = core(sel);
            let peak = a
                .history()
                .take(motion::WINDOW)
                .filter_map(|s| s.hardware.cores.get(id).copied())
                .reduce(f64::max);
            let title = format!(
                "{}  /  recent usage · peak {}",
                t.rows[sel].cells[0],
                pct(peak)
            );
            frame(c, 0, bottom - detail, w, detail, &title);
        }
        if a.query.is_empty() {
            return;
        }
    }
    for i in first..(first + height).min(count) {
        let id = core(i);
        let tone = if i == sel { Accent } else { Blue };
        let metric = |h: &Hardware| h.cores.get(id).copied();
        gauge(a, c, (22, top + 2 + i - first, bar), metric, tone, progress);
        if i == sel && detail > 0 {
            motion::wave(
                c,
                (2, bottom - detail + 1, w - 4, detail - 2),
                &history(a, metric),
                None,
                tone,
                progress,
            );
        }
    }
}

fn topic<'a>(a: &App, name: &'a str) -> (&'a str, &'a str) {
    if a.page == 5 {
        let Some(label) = name.strip_prefix("Network · ") else {
            return name.split_once(" · ").unwrap_or(("Host & inventory", name));
        };
        let group = match label.split_whitespace().next() {
            Some("TCP") if label.contains("min/med/max") || label.contains("live retransmits") => {
                "Network · TCP diagnostics"
            }
            Some("TCP" | "IPv4" | "IPv6" | "UDPv4" | "UDPv6" | "ICMPv4" | "ICMPv6") => {
                "Network · Protocol counters"
            }
            _ => "Network · Interfaces",
        };
        return (group, label);
    }
    if a.tab == 2
        && let Some(parts) = name.split_once(" · ")
    {
        return parts;
    }
    let group = match name {
        "Total CPU" | "Load · 1 / 5 / 15 min" => "CPU",
        "Memory" | "Swap" => "RAM",
        "GPU" | "VRAM" => "GPU",
        "Root filesystem" | "Disk I/O" => "Disk",
        "Uptime" => "Uptime & power",
        s if s.starts_with("Battery") => "Uptime & power",
        _ => "Sensors",
    };
    (group, name)
}

fn grid(
    a: &App,
    c: &mut Canvas,
    t: &Table,
    (w, top, bottom): (usize, usize, usize),
    offset: usize,
) {
    let sel = a.index.min(t.rows.len() - 1);
    let title = if offset > 0 {
        "POWER & SENSORS"
    } else {
        tabs(a.page)[a.tab]
    };
    frame(c, 0, top, w, bottom - top, &title.to_uppercase());
    // Pack each topic by its actual label and value widths, not fixed table columns.
    let mut bands = vec![];
    let mut cursor = 0;
    let mut index = offset;
    let readings: Vec<_> = t.rows[offset..]
        .iter()
        .map(|r| {
            let (title, label) = topic(a, &r.cells[0]);
            (title, label, r.cells[1].as_str())
        })
        .collect();
    for group in readings.chunk_by(|l, r| l.0 == r.0) {
        let title = group[0].0;
        bands.push((title, index, &group[..0], 0));
        // Size lanes from the labels and their units, not a changing number of digits.
        let needed = group
            .iter()
            .map(|(_, label, _)| {
                let reserve = if label.contains("min/med/max") {
                    34
                } else if offset > 0 {
                    8
                } else {
                    13
                };
                width(label) + reserve + 6
            })
            .max()
            .unwrap();
        let cols = ((w - 2) / needed.max(if offset > 0 { 37 } else { 48 }))
            .max(1)
            .min(group.len());
        for rows in group.chunks(cols) {
            if (index..index + rows.len()).contains(&sel) {
                cursor = bands.len();
            }
            bands.push((title, index, rows, cols));
            index += rows.len();
        }
    }
    let height = bottom - top - 2;
    let first = start(cursor, bands.len(), height);
    for (j, &(title, index, rows, cols)) in bands.iter().skip(first).take(height).enumerate() {
        let y = top + j + 1;
        if rows.is_empty() || j == 0 {
            c.put(2, y, &"─".repeat(w - 4), Dim);
            line(c, 3, y, w - 6, &format!(" {title} "), Bold);
            continue;
        }
        for (k, &(_, label, value)) in rows.iter().enumerate() {
            let x = k * (w - 2) / cols;
            let n = (k + 1) * (w - 2) / cols - x;
            let tone = if label.contains(" TX ") {
                Purple
            } else if label.contains(" RX ") {
                Blue
            } else {
                Accent
            };
            let i = index + k;
            readout(c, (x + 1, y, n), label, value, i == sel, tone);
            let trend = n / 3;
            let value_space = 10;
            if (a.tab == 2 || label.ends_with("packets/s") || label.ends_with("B/pkt"))
                && width(value) <= value_space
                && width(label) + value_space + trend + 8 <= n
            {
                let metric = |s: &Snapshot| {
                    let source = if a.page == 5 {
                        &s.system
                    } else {
                        &s.hardware.sensors
                    };
                    // Multiple devices can report the same chip and channel name.
                    let mut matches = source.iter().filter(|m| m.name == t.rows[i].cells[0]);
                    let m = matches.next()?;
                    if matches.next().is_some() {
                        return None;
                    }
                    m.value
                        .split_whitespace()
                        .next()?
                        .trim_end_matches('%')
                        .parse()
                        .ok()
                };
                let spark = chart(a, trend, metric, None);
                c.put(
                    x + n - value_space - trend - 2,
                    y,
                    &spark,
                    if i == sel { Selected } else { tone },
                );
            }
            if k > 0 {
                c.put(x + 1, y, "│", Dim);
            }
        }
    }
    // Without detailed counters the inventory can be just a few items. Use the
    // spare rows for source coverage rather than stretching those items apart.
    let y = top + bands.len() + 2;
    if a.page == 5 && a.query.is_empty() && y + 3 < bottom && !a.update.snapshot.sources.is_empty()
    {
        c.put(2, y, &"─".repeat(w - 4), Dim);
        c.put(3, y, " Coverage  /  c for details ", Bold);
        for (i, src) in a
            .update
            .snapshot
            .sources
            .iter()
            .take(bottom - y - 2)
            .enumerate()
        {
            line(c, 4, y + 1 + i, 20, &src.name, Normal);
            line(c, 25, y + 1 + i, 12, &src.state, color(&src.state));
            line(c, 38, y + 1 + i, w - 41, &src.detail, Dim);
        }
    }
}

pub(super) fn draw(a: &App, c: &mut Canvas, t: &Table, w: usize, top: usize, bottom: usize) {
    if t.rows.is_empty() {
        frame(
            c,
            0,
            top,
            w,
            bottom - top,
            &tabs(a.page)[a.tab].to_uppercase(),
        );
        line(c, 3, top + 1, w - 6, t.empty, Dim);
        return;
    }
    let cols = columns(a, w, bottom - top);
    let mut grid_top = top;
    if cols > 0 {
        cards(a, c, Some(t), (w, top, cols), 1.);
        grid_top += 20 / cols;
    }
    if (a.page, a.tab) == (4, 1) {
        cores(a, c, Some(t), (w, top, bottom), 1.);
    } else {
        grid(a, c, t, (w, grid_top, bottom), if cols > 0 { 8 } else { 0 });
    }
    let count = t.rows.len();
    let pos = format!(" {} / {count} ", a.index.min(count - 1) + 1);
    c.put(w - pos.len() - 2, grid_top, &pos, Dim);
    paint(a, c, w, top, bottom, 1.);
}

pub(super) fn paint(a: &App, c: &mut Canvas, w: usize, top: usize, bottom: usize, progress: f64) {
    if !a.query.is_empty() {
        return;
    }
    let cols = columns(a, w, bottom - top);
    if cols > 0 {
        cards(a, c, None, (w, top, cols), progress);
    } else if (a.page, a.tab) == (4, 1) {
        cores(a, c, None, (w, top, bottom), progress);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> App {
        let mut a = App::new(Update {
            snapshot: Snapshot {
                at: 1,
                hardware: Hardware {
                    cpu: Some(75.),
                    cores: vec![0.; 16],
                    gpu: Some(6.5),
                    load: vec![1.55, 1.60, 1.70],
                    ram_used: 8 << 30,
                    ram_total: 16 << 30,
                    disk_used: Some(64 << 30),
                    disk_total: Some(128 << 30),
                    sensors: (0..32)
                        .map(|i| Metric {
                            name: format!("coretemp · Core {i}"),
                            value: "43.5 °C".into(),
                        })
                        .collect(),
                    ..Default::default()
                },
                system: vec![
                    Metric {
                        name: "Network · tailscale0 RX mean B/pkt".into(),
                        value: "1234.5".into(),
                    },
                    Metric {
                        name: "Network · TCP retransmitted segments".into(),
                        value: "888".into(),
                    },
                ],
                ..Default::default()
            },
            events: vec![],
            persistent: false,
            cfg: Settings::default(),
        });
        a.update.snapshot.at = 2;
        a.update.snapshot.hardware.cores[15] = 100.;
        a.frames.push_back(a.update.snapshot.clone());
        a
    }

    fn view(a: &App, w: usize, h: usize) -> Canvas {
        let mut c = Canvas::new(w, h);
        draw(a, &mut c, &a.table(), w, 5, h - 2);
        c
    }

    #[test]
    fn wide_core_meter_animates_without_changing_selected_reading() {
        let mut a = app();
        a.change(4, 1);
        a.index = 15;
        let mut c = view(&a, 124, 36);
        let end = c.plain();
        assert!(end.contains("CPU 15  /  recent usage"));
        let filled = |text: &str| {
            text.lines()
                .find(|l| l.contains("› CPU 15"))
                .unwrap()
                .matches('█')
                .count()
        };
        assert!(filled(&end) > 50);
        paint(&a, &mut c, 124, 5, 34, 0.5);
        assert!(filled(&c.plain()) < filled(&end));
        assert!(c.plain().contains("100.0%"));
        paint(&a, &mut c, 124, 5, 34, 1.);
        assert_eq!(end, c.plain());
        a.query = "CPU 15".into();
        assert!(filled(&view(&a, 52, 13).plain()) > 25);
    }

    #[test]
    fn groups_fit_real_labels_and_follow_the_inspector_cursor() {
        let mut a = app();
        for (page, tab) in [(4, 0), (4, 2), (5, 0)] {
            a.change(page, tab);
            let wide = view(&a, 124, 36).plain();
            assert!(!wide.contains('…'));
            for (i, row) in a.table().rows.iter().enumerate() {
                a.index = i;
                let label = topic(&a, &row.cells[0]).1;
                assert!(wide.contains(label));
                let text = view(&a, 52, 13).plain();
                assert!(text.contains(&format!("› {label}")), "{text}");
            }
        }
    }
}
