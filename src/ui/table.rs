use super::*;

pub(super) fn column_style(label: &str, value: &str, fallback: Style) -> Style {
    if value == "—" || value.is_empty() {
        return Dim;
    }
    match label {
        "PID" | "Time" | "Age" | "User" | "Nice" => Dim,
        "Rx" | "Rx packets" | "Received" => Blue,
        "Tx" | "Tx packets" | "Sent" => Purple,
        "CPU" | "GPU" => match value.trim_end_matches('%').parse::<f64>() {
            Ok(n) if n >= 90. => Bad,
            Ok(n) if n >= 70. => Warn,
            Ok(n) if n > 0. => Good,
            _ => Dim,
        },
        "Drops" | "Errors" if value != "0" => Warn,
        "Level" | "Coverage" | "Observed" => match value {
            "Idle" => Good,
            _ => color(value),
        },
        "State" => match value {
            "ESTABLISHED" | "R" => Good,
            "LISTEN" | "UNCONN" => Blue,
            "Z" | "D" | "CLOSE_WAIT" => Warn,
            _ => Dim,
        },
        "Devices" => Accent,
        "Process" | "App" | "Event" if fallback == Normal => Bold,
        _ => fallback,
    }
}

pub(super) fn numeric(label: &str) -> bool {
    matches!(
        label,
        "PID"
            | "CPU"
            | "Memory"
            | "GPU"
            | "Read"
            | "Write"
            | "Rx"
            | "Tx"
            | "Threads"
            | "Nice"
            | "Duration"
            | "Age"
            | "Rx packets"
            | "Tx packets"
            | "Received"
            | "Sent"
            | "Drops"
            | "Errors"
            | "Sockets"
    )
}

// Compact the flexible columns before losing trailing fields. Painting and hit
// testing use the same (clipped) cell ranges, including numeric padding.
fn layout(t: &Table, w: usize) -> Vec<std::ops::Range<usize>> {
    let available = w.saturating_sub(2);
    let mut cols = t.widths.clone();
    let mut total: usize = cols.iter().sum();
    if total > available {
        for (n, &label) in cols.iter_mut().zip(&t.headings) {
            let min = match label {
                "Process" => 15,
                "CPU" => 8,
                "GPU" | "Threads" | "Drops" | "Errors" => 7,
                "User" => 6,
                "Memory" | "State" if *n <= 9 => 6,
                "Devices" | "Tx" | "Rx" | "Read" | "Write" => 9,
                "App" if *n > 20 => 15,
                "App" | "Source" | "Received" | "Sent" => 10,
                "Resource" if *n == 16 => 13,
                "Observed" | "State" => 12,
                "Permission" => 11,
                "Age" | "Duration" => 8,
                "Type" => 5,
                "Remote" | "Address" => 21,
                "Event" => 26,
                _ => continue,
            };
            let cut = n.saturating_sub(min).min(total - available);
            *n -= cut;
            total -= cut;
        }
    }
    if total < available && !cols.is_empty() {
        let flex = if let Some(i) = t.headings.iter().position(|&label| label == "Event") {
            i
        } else if cols.len() < 4 {
            cols.len() - 1
        } else {
            0
        };
        cols[flex] += available - total;
    }
    let mut x = 2;
    let mut visible = Vec::new();
    for n in cols {
        if x + 5 >= w {
            break;
        }
        let end = (x + n).min(w);
        visible.push(x..end);
        x = end;
    }
    visible
}

fn header_keys(t: &Table) -> &'static [char] {
    match (t.sort, t.headings.get(2)) {
        (None, _) => &[],
        (_, Some(&"Read")) => columns::keys("I/O"),
        _ => columns::keys("Processes"),
    }
}

pub(super) fn column_at(t: &Table, w: usize, x: usize) -> Option<usize> {
    layout(t, w)
        .iter()
        .take(header_keys(t).len())
        .position(|range| range.contains(&x))
}

impl App {
    /// Laid out like the live tables: sections above, lit letters in the heading, and the same
    /// cursor with its trail.
    pub(super) fn draw_table(&self, c: &mut Canvas, t: &Table) {
        let (w, h, p, v) = (c.w, c.h, palette(), &self.view);
        let (count, room) = (t.rows.len(), h.saturating_sub(6));
        let sel = self.index.min(count.saturating_sub(1));
        let note = match count {
            0 => String::new(),
            _ => format!("{} of {count}", sel + 1),
        };
        v.sections(c, w, &note);

        let columns = layout(t, w);
        let keys = header_keys(t);
        for (i, (&label, range)) in t.headings.iter().zip(&columns).enumerate() {
            let n = range.len() - 1;
            let pad = if numeric(label) {
                n.saturating_sub(width(label))
            } else {
                0
            };
            let x = range.start + pad;
            let sorted = t.sort.filter(|s| s.0 == i);
            let plain = if keys.is_empty() { p.muted } else { p.text };
            let tone = if sorted.is_some() { p.accent } else { plain };
            let end = c.fit(x, 3, n - pad, label, tone, true);
            let key = keys.get(i).and_then(|k| label.find(*k));
            if let Some(j) = key.filter(|j| x + j + 1 < end || width(label) <= n) {
                c.bold(x + j, 3, &label[j..j + 1], p.accent);
            }
            if let Some((_, desc)) = sorted {
                let at = if pad > 0 { x - 1 } else { end };
                c.bold(at, 3, if desc { "▾" } else { "▴" }, p.accent);
            }
        }
        let start = v.scroll(count, sel, room);
        for (j, r) in t.rows.iter().skip(start).take(room).enumerate() {
            let (y, on) = (4 + j, j + start == sel);
            let glow = v.glow(&self.trail_key(j + start));
            if glow > 0. {
                c.fill(0, y, w, mix(p.bg, mix(p.select, p.accent, 0.35), glow));
            }
            if on {
                c.fill(0, y, w, p.select);
                c.put(0, y, "▌", p.accent);
            }
            for (i, (&label, range)) in t.headings.iter().zip(&columns).enumerate() {
                let Some(text) = r.cells.get(i) else { break };
                // An idle device has one note that spans the remaining columns.
                let n = if i + 1 == r.cells.len() {
                    w - range.start
                } else {
                    range.len() - 1
                };
                let pad = if numeric(label) {
                    n.saturating_sub(width(text))
                } else {
                    0
                };
                let fallback = if i == 0 { r.style } else { Normal };
                let style = column_style(label, text, fallback);
                let tone = if matches!(label, "Process" | "App") && style != Dim {
                    p.app(text.trim_start_matches([' ', '└']))
                } else {
                    p.tone(style)
                };
                c.fit(range.start + pad, y, n - pad, text, tone, on && i == 0);
            }
        }
        if count == 0 {
            let text = if self.query.is_empty() {
                t.empty
            } else {
                "Nothing matches this filter"
            };
            c.put(2, 4, text, p.muted);
        }
    }
    /// The trail follows places in a list, because a table can be sorted by anything.
    pub(super) fn trail_key(&self, row: usize) -> String {
        format!("{} {} {row}", self.page, self.tab)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_values_never_look_like_traffic_or_usage() {
        for label in ["Tx", "Rx", "CPU", "GPU"] {
            assert_eq!(column_style(label, "—", Normal), Dim);
        }
        assert_eq!(column_style("Tx", "1.0K/s", Normal), Purple);
        assert_eq!(column_style("Rx", "1.0K/s", Normal), Blue);
        assert_eq!(column_style("CPU", "102.4%", Normal), Bad);
        assert_eq!(column_style("Level", "warning", Normal), Warn);
    }

    fn app() -> App {
        App::new(
            Update {
                snapshot: Snapshot::default(),
                events: vec![],
                persistent: false,
                cfg: Settings::default(),
            },
            0.,
        )
    }
    fn draw(app: &App, t: &Table, w: usize) -> String {
        let mut c = Canvas::new(w, 24);
        app.draw_table(&mut c, t);
        c.plain()
    }

    #[test]
    fn compact_network_keeps_both_rates() {
        let mut app = app();
        app.change(NETWORK, 1);
        let plain = draw(&app, &app.table(), 80);
        assert!(plain.contains("Tx") && plain.contains("Rx"));
        assert_eq!(column_at(&app.table(), 80, 4), None);
    }

    #[test]
    fn header_letters_and_clicks_target_the_same_sortable_columns() {
        let mut app = app();
        for tab in 1..=3 {
            app.change(OVERVIEW, tab);
            let t = app.table();
            let plain = draw(&app, &t, 120);
            let header = plain.lines().nth(3).unwrap();
            for (i, label) in t.headings.iter().enumerate() {
                let x = width(header.split_once(label).unwrap().0);
                let expected = (tab != 2).then_some(i);
                assert_eq!(column_at(&t, 120, x), expected);
                if let Some(i) = expected {
                    let key = header_keys(&t)[i];
                    assert!(label.contains(key));
                    assert!(!"HLGjkhlgztcqfid/?:!".contains(key));
                    assert_eq!(columns::shortcut(tabs(OVERVIEW)[tab], key), Some(i));
                }
            }
            assert_eq!(column_at(&t, 120, 1), None);
            assert_eq!(column_at(&t, 120, 120), None);
        }
    }

    #[test]
    fn sorting_uses_exact_values_and_keeps_missing_last() {
        let mut app = app();
        app.change(OVERVIEW, 1);
        for (pid, cpu) in [(1, Some(2.01)), (2, Some(2.02)), (3, None), (4, Some(0.))] {
            app.update.snapshot.processes.push(Process {
                pid,
                cpu,
                ..Default::default()
            });
        }
        let mut t = app.table();
        let pids = |t: &Table| t.rows.iter().filter_map(|r| r.pid).collect::<Vec<_>>();
        assert_eq!(pids(&t), [2, 1, 4, 3]);
        columns::order(&mut t, "Processes", 2, true);
        assert_eq!(pids(&t), [4, 1, 2, 3]);
    }

    #[test]
    fn compact_process_table_aligns_numbers_and_keeps_state() {
        let mut app = app();
        app.change(OVERVIEW, 1);
        app.update.snapshot.processes.push(Process {
            pid: 1234567,
            cpu: Some(5.2),
            state: "R".into(),
            ..Default::default()
        });
        let mut t = app.table();
        let plain = draw(&app, &t, 80);
        let mut lines = plain.lines().skip(3);
        let header = lines.next().unwrap();
        let row = lines.next().unwrap();
        for (label, value) in [("PID", "1234567"), ("CPU", "5.2%"), ("State", "R")] {
            let x = |s: &str, text: &str| width(s.split_once(text).unwrap().0);
            let offset = if label == "State" {
                0
            } else {
                value.len() - label.len()
            };
            assert_eq!(x(header, label), x(row, value) + offset);
        }
        assert!(row.contains('▌'));
        let arrow = width(header.split_once("▾CPU").unwrap().0);
        assert_eq!(column_at(&t, 80, arrow), Some(2));
        t.sort = Some((2, false));
        assert!(draw(&app, &t, 80).contains("▴CPU"));
    }
}
