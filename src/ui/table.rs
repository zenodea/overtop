use super::render::{frame, line};
use super::*;
use crate::terminal::width;

pub(super) fn column_style(label: &str, value: &str, fallback: Style) -> Style {
    if value == "—" || value.is_empty() {
        return Dim;
    }
    match label {
        "PID" | "UTC" | "AGE" | "USER" | "NICE" => Dim,
        "DOWN" | "↓ RX" | "RX PACKETS" | "RECEIVED" => Blue,
        "UP" | "↑ TX" | "TX PACKETS" | "SENT" => Purple,
        "CPU" | "GPU" => match value.trim_end_matches('%').parse::<f64>() {
            Ok(n) if n >= 90. => Bad,
            Ok(n) if n >= 70. => Warn,
            Ok(n) if n > 0. => Good,
            _ => Dim,
        },
        "DROPS" | "ERRORS" if value != "0" => Warn,
        "LEVEL" | "COVERAGE" | "OBSERVED" => match value {
            "Idle" => Good,
            _ => color(value),
        },
        "STATE" => match value {
            "ESTABLISHED" | "R" => Good,
            "LISTEN" | "UNCONN" => Blue,
            "Z" | "D" | "CLOSE_WAIT" => Warn,
            _ => Dim,
        },
        "ACCESS" => Accent,
        "PROCESS" | "APP / EXECUTABLE" | "APP" | "EVENT" if fallback == Normal => Bold,
        _ => fallback,
    }
}

fn numeric(label: &str) -> bool {
    matches!(
        label,
        "PID"
            | "COUNT"
            | "CPU"
            | "RAM"
            | "GPU"
            | "READ"
            | "WRITE"
            | "DOWN"
            | "UP"
            | "THREADS"
            | "NICE"
            | "DURATION"
            | "AGE"
            | "↑ TX"
            | "↓ RX"
            | "RX PACKETS"
            | "TX PACKETS"
            | "RECEIVED"
            | "SENT"
            | "DROPS"
            | "ERRORS"
            | "SOCKETS"
    )
}

// Compact the flexible columns before losing trailing fields. Keep READING at
// x=29 even on narrow displays: the per-core meter is painted over this text.
fn widths(t: &Table, available: usize) -> Vec<usize> {
    let mut cols = t.widths.clone();
    let mut total: usize = cols.iter().sum();
    if total > available {
        for (n, &label) in cols.iter_mut().zip(&t.headings) {
            let min = match label {
                "PROCESS" | "APP / EXECUTABLE" => 15,
                "CPU" => 8,
                "GPU" | "THREADS" | "DROPS" | "ERRORS" => 7,
                "USER" => 6,
                "RAM" | "STATE" if *n <= 9 => 6,
                "ACCESS" | "UP" | "DOWN" | "READ" | "WRITE" | "↓ RX" | "↑ TX" => 9,
                "APP" | "SOURCE" | "RECEIVED" | "SENT" => 10,
                "RESOURCE" if *n == 16 => 13,
                "OBSERVED" | "STATE" => 12,
                "PERMISSION" => 11,
                "AGE" | "DURATION" => 8,
                "NET" => 5,
                "REMOTE" | "BIND ADDRESS" => 21,
                "EVENT" => 26,
                _ => continue,
            };
            let cut = n.saturating_sub(min).min(total - available);
            *n -= cut;
            total -= cut;
        }
    }
    if total < available && !cols.is_empty() {
        let flex = if let Some(i) = t.headings.iter().position(|&label| label == "EVENT") {
            i
        } else if cols.len() < 4 {
            cols.len() - 1
        } else {
            0
        };
        cols[flex] += available - total;
    }
    cols
}

pub(super) fn draw_table(
    c: &mut Canvas,
    t: &Table,
    w: usize,
    top: usize,
    bottom: usize,
    selected: usize,
    title: &str,
) {
    if bottom <= top + 3 || w < 8 {
        return;
    }
    frame(c, 0, top, w, bottom - top, title);
    let count = t.rows.len();
    let sel = selected.min(count.saturating_sub(1));
    if count > 0 {
        let detail = format!(" {} / {} ", sel + 1, count);
        if width(title) + detail.len() + 10 < w {
            c.put(w - detail.len() - 2, top, &detail, Dim);
        }
    }
    let height = bottom - top - 3;
    let start = sel
        .saturating_sub(height / 2)
        .min(count.saturating_sub(height));
    let columns = widths(t, w - 6);
    let mut row = |y, cells: &[String], active, style| {
        if active {
            c.put(1, y, &" ".repeat(w - 2), Selected);
            c.put(2, y, "›", Selected);
        }
        let mut x = 4;
        for (i, (&label, &n)) in t.headings.iter().zip(&columns).enumerate() {
            if x + 3 >= w - 2 {
                break;
            }
            let (text, ink) = if cells.is_empty() {
                (label, Dim)
            } else if let Some(value) = cells.get(i) {
                let fallback = if i == 0 { style } else { Normal };
                (value.as_str(), column_style(label, value, fallback))
            } else {
                break;
            };
            // An idle privacy resource has one history note spanning the remaining columns.
            let n = if i + 1 == cells.len() {
                w - 2 - x
            } else {
                n.min(w - 2 - x)
            };
            let pad = if numeric(label) {
                (n - 1).saturating_sub(width(text))
            } else {
                0
            };
            line(
                c,
                x + pad,
                y,
                n - 1 - pad,
                text,
                if active { Selected } else { ink },
            );
            x += n;
        }
    };
    row(top + 1, &[], false, Dim);
    for (j, r) in t.rows.iter().skip(start).take(height).enumerate() {
        row(top + j + 2, &r.cells, j + start == sel, r.style);
    }
    if count == 0 {
        line(c, 4, top + 2, w - 7, t.empty, Dim);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_values_never_look_like_traffic_or_usage() {
        for label in ["UP", "↓ RX", "CPU", "GPU"] {
            assert_eq!(column_style(label, "—", Normal), Dim);
        }
        assert_eq!(column_style("↑ TX", "1.0K/s", Normal), Purple);
        assert_eq!(column_style("DOWN", "1.0K/s", Normal), Blue);
        assert_eq!(column_style("CPU", "102.4%", Normal), Bad);
        assert_eq!(column_style("LEVEL", "warning", Normal), Warn);
    }

    fn app() -> App {
        App::new(Update {
            snapshot: Snapshot::default(),
            events: vec![],
            persistent: false,
            cfg: Settings::default(),
        })
    }

    #[test]
    fn compact_network_keeps_both_rates_and_cores_keep_meter_origin() {
        let mut app = app();
        app.page = 3;
        let mut c = Canvas::new(80, 6);
        draw_table(&mut c, &app.table(), 80, 0, 6, 0, "Network");
        let plain = c.plain();
        assert!(plain.contains("↑ TX") && plain.contains("↓ RX"));
        app.page = 4;
        app.tab = 1;
        for available in [46, 74, 106] {
            assert_eq!(widths(&app.table(), available)[0], 25);
        }
    }

    #[test]
    fn compact_process_table_aligns_numbers_and_keeps_state() {
        let mut app = app();
        app.update.snapshot.processes.push(Process {
            pid: 1234567,
            cpu: Some(5.2),
            state: "R".into(),
            ..Default::default()
        });
        let mut c = Canvas::new(80, 6);
        draw_table(&mut c, &app.table(), 80, 0, 6, 0, "Processes");
        let plain = c.plain();
        let mut lines = plain.lines().skip(1);
        let header = lines.next().unwrap();
        let row = lines.next().unwrap();
        for (label, value) in [("PID", "1234567"), ("CPU", "5.2%"), ("STATE", "R")] {
            let x = |s: &str, text: &str| width(s.split_once(text).unwrap().0);
            let offset = if label == "STATE" {
                0
            } else {
                value.len() - label.len()
            };
            assert_eq!(x(header, label), x(row, value) + offset);
        }
        assert!(row.contains('›'));
    }
}
