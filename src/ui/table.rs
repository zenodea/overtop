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

pub(super) fn numeric(label: &str) -> bool {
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

// Compact the flexible columns before losing trailing fields. Painting and hit
// testing use the same (clipped) cell ranges, including numeric padding.
fn layout(t: &Table, w: usize) -> Vec<std::ops::Range<usize>> {
    let available = w.saturating_sub(6);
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
    let mut x = 4;
    let mut visible = Vec::new();
    for n in cols {
        if x + 5 >= w {
            break;
        }
        let end = (x + n).min(w - 2);
        visible.push(x..end);
        x = end;
    }
    visible
}

fn header_keys(t: &Table) -> &'static [char] {
    match (t.sort, t.headings.as_slice()) {
        (None, _) => &[],
        (_, [_, "COUNT", ..]) => columns::keys(1),
        (_, [_, _, "READ", ..]) => columns::keys(3),
        _ => columns::keys(0),
    }
}

pub(super) fn column_at(t: &Table, w: usize, x: usize) -> Option<usize> {
    layout(t, w)
        .iter()
        .take(header_keys(t).len())
        .position(|range| range.contains(&x))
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
    let columns = layout(t, w);
    let keys = header_keys(t);
    let mut row = |y, cells: &[String], active, style| {
        if active {
            c.put(1, y, &" ".repeat(w - 2), Selected);
            c.put(2, y, "›", Selected);
        }
        for (i, (&label, range)) in t.headings.iter().zip(&columns).enumerate() {
            let x = range.start;
            let sorted = t.sort.filter(|&(col, _)| i == col);
            let (text, ink) = if cells.is_empty() {
                (label, if sorted.is_some() { Normal } else { Dim })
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
                range.len()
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
            if cells.is_empty()
                && let Some(key) = keys.get(i)
            {
                // Sortable labels are ASCII. Overlay only a letter that survived clipping.
                if let Some(j) = label.find(key.to_ascii_uppercase())
                    && (label.len() < n || j < n - 2)
                {
                    c.put(x + pad + j, y, &label[j..j + 1], Accent);
                }
                if let Some((_, desc)) = sorted {
                    let arrow = if pad > 0 {
                        pad - 1
                    } else {
                        label.len().min(n - 1)
                    };
                    c.put(x + arrow, y, if desc { "↓" } else { "↑" }, Accent);
                }
            }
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
    fn compact_network_keeps_both_rates() {
        let mut app = app();
        app.page = 3;
        let mut c = Canvas::new(80, 6);
        draw_table(&mut c, &app.table(), 80, 0, 6, 0, "Network");
        let plain = c.plain();
        assert!(plain.contains("↑ TX") && plain.contains("↓ RX"));
        assert_eq!(column_at(&app.table(), 80, 4), None);
    }

    #[test]
    fn header_letters_and_clicks_target_the_same_sortable_columns() {
        let mut app = app();
        for tab in 0..=3 {
            app.change(1, tab);
            let t = app.table();
            let mut c = Canvas::new(120, 6);
            draw_table(&mut c, &t, 120, 0, 6, 0, "");
            let plain = c.plain();
            let header = plain.lines().nth(1).unwrap();
            for (i, label) in t.headings.iter().enumerate() {
                let x = width(header.split_once(label).unwrap().0);
                let expected = (tab != 2 && (tab != 1 || i < 7)).then_some(i);
                assert_eq!(column_at(&t, 120, x), expected);
                if let Some(i) = expected {
                    let key = header_keys(&t)[i];
                    assert!(label.contains(key.to_ascii_uppercase()));
                    assert!(!"cfthjklLqs".contains(key));
                    assert_eq!(columns::shortcut(tab, key), Some(i));
                }
            }
            assert_eq!(column_at(&t, 120, 3), None);
            assert_eq!(column_at(&t, 120, 118), None);
        }
    }

    #[test]
    fn grouped_cpu_uses_unrounded_totals_and_keeps_missing_last() {
        let mut app = app();
        app.change(1, 1);
        for (pid, name, cpu) in [
            (1, "A", Some(2.01)),
            (2, "B", Some(1.01)),
            (3, "B", Some(1.01)),
            (4, "C", None),
            (5, "D", Some(0.)),
        ] {
            app.update.snapshot.processes.push(Process {
                pid,
                name: name.into(),
                cpu,
                ..Default::default()
            });
        }
        let mut t = app.table();
        let names = |t: &Table| {
            t.rows
                .iter()
                .map(|r| r.cells[0].as_str())
                .collect::<String>()
        };
        assert_eq!(names(&t), "BADC");
        columns::order(&mut t, 1, 2, true);
        assert_eq!(names(&t), "DABC");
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
        let mut t = app.table();
        draw_table(&mut c, &t, 80, 0, 6, 0, "Processes");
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
        let arrow = width(header.split_once("↓CPU").unwrap().0);
        assert_eq!(column_at(&t, 80, arrow), Some(2));
        t.sort = Some((2, false));
        draw_table(&mut c, &t, 80, 0, 6, 0, "Processes");
        assert!(c.plain().contains("↑CPU"));
    }
}
