use super::*;

pub(super) fn column_style(label: &str, value: &str, fallback: Style) -> Style {
    if value == "—" || value.is_empty() {
        return Dim;
    }
    match label {
        "PID" | "Time" | "Age" | "User" | "Nice" => Dim,
        "Rx" | "Rx packets" | "Received" | "Address" | "Host" => Blue,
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
            "Z" | "D" => Warn,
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
                "PID" => 8,
                "CPU" | "Tx" => 7,
                "GPU" => 5,
                "Threads" | "Drops" | "Errors" => 9,
                "User" => 6,
                "State" if *n <= 9 => 6,
                "Memory" => 7,
                "Rx" => 8,
                "Devices" | "Read" | "Write" => 9,
                "App" if *n >= 20 => 15,
                "App" | "Source" | "Received" | "Sent" => 10,
                "State" => 12,
                "Age" => 8,
                "Address" => 21,
                "Event" => 26,
                _ => continue,
            };
            let cut = n.saturating_sub(min).min(total - available);
            *n -= cut;
            total -= cut;
        }
    }
    if total < available && !cols.is_empty() {
        let flex = if let Some(i) = t
            .headings
            .iter()
            .position(|&label| matches!(label, "Event" | "Address" | "Evidence"))
        {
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
    // Download and upload read as one column, but each half sorts on its own.
    if let Some(i) = pair(t).filter(|i| i + 1 < visible.len()) {
        let end = visible[i + 1].end;
        let end = end - if i + 2 < visible.len() { 3 } else { 0 };
        visible[i].end = end - 3;
        visible[i + 1] = end - 3..end;
    }
    visible
}

/// Where "Rx" stands right before "Tx".
fn pair(t: &Table) -> Option<usize> {
    t.headings.windows(2).position(|w| w == ["Rx", "Tx"])
}

pub(super) fn column_at(t: &Table, w: usize, x: usize) -> Option<usize> {
    layout(t, w)
        .iter()
        .take(t.keys.len())
        .position(|range| range.contains(&x))
}

/// Measured as nothing, or not measured at all.
fn quiet(text: &str) -> bool {
    matches!(text, "" | "—" | "-" | "0" | "0B" | "0B/s" | "0.0%")
}

impl App {
    /// Laid out like the live tables: sections above, lit letters in the heading, and the same
    /// cursor with its trail.
    pub(super) fn draw_table(&self, c: &mut Canvas, t: &Table) {
        let (h, p, v) = (c.h, palette(), &self.view);
        let w = v.main(c.w);
        let (count, room) = (t.rows.len(), h.saturating_sub(6));
        let sel = self.index.min(count.saturating_sub(1));
        let note = match count {
            0 => String::new(),
            _ => format!("{} of {count}", sel + 1),
        };
        v.sections(c, w, &note);

        let columns = layout(t, w);
        // The last column runs up to the edge, the others keep a gap.
        let room_in = |i: usize| match columns[i].len() {
            _ if i + 1 == t.headings.len() => w - columns[i].start,
            n => n.saturating_sub(1),
        };
        let rates = pair(t).filter(|i| i + 1 < columns.len());
        let rates_end = rates.map_or(0, |i| columns[i + 1].end);
        for (i, (&label, range)) in t.headings.iter().zip(&columns).enumerate() {
            let sorted = t.sort.filter(|s| s.0 == i).map(|s| s.1);
            let (mut x, mut n, mut text) = (range.start, room_in(i), label.to_string());
            if Some(i) == rates {
                (x, n, text) = (rates_end - 7, 3, "Rx↓".into());
                c.put(rates_end - 4, 3, "/", p.muted);
            } else if i > 0 && Some(i - 1) == rates {
                (x, n, text) = (rates_end - 3, 3, "Tx↑".into());
            } else if numeric(label) {
                let pad = n.saturating_sub(width(label));
                (x, n) = (x + pad, n - pad);
            }
            let plain = if t.keys.is_empty() { p.muted } else { p.text };
            let tone = if sorted.is_some() { p.accent } else { plain };
            let end = c.fit(x, 3, n, &text, tone, true);
            let key = t.keys.get(i).and_then(|k| label.find(*k));
            if let Some(j) = key.filter(|j| x + j + 1 < end || width(&text) <= n) {
                c.bold(x + j, 3, &label[j..j + 1], p.accent);
            }
            if let Some(turned) = sorted {
                let at = if numeric(label) && text != "Tx↑" {
                    x - 1
                } else {
                    end
                };
                c.bold(at, 3, if turned { "▴" } else { "▾" }, p.accent);
            }
        }
        let start = v.scroll(v.slot(), count, sel, room);
        v.chosen.set(t.rows.get(sel).and_then(|r| r.pid));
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
            // Whatever does nothing right now steps back, as in the list of apps.
            let busy = |(label, text): (&&str, &String)| {
                matches!(*label, "CPU" | "Read" | "Write" | "Rx" | "Tx") && !quiet(text)
            };
            let idle = r.pid.is_some() && !on && !t.headings.iter().zip(&r.cells).any(busy);
            for (i, (&label, range)) in t.headings.iter().zip(&columns).enumerate() {
                let Some(text) = r.cells.get(i) else { break };
                let (x, n) = (range.start, room_in(i));
                if Some(i) == rates {
                    let speed = |i: usize| r.cells[i].trim_end_matches("/s").to_string();
                    let (down, up) = (speed(i), speed(i + 1));
                    if quiet(&down) && quiet(&up) {
                        c.right(rates_end, y, "-/-", p.faint);
                        continue;
                    }
                    let shown = |s: String| if s == "—" { "-".into() } else { s };
                    let (down, up) = (shown(down), shown(up));
                    let x = c.put(rates_end - down.len() - up.len() - 1, y, &down, p.rx);
                    let x = c.put(x, y, "/", p.muted);
                    c.put(x, y, &up, p.tx);
                    continue;
                }
                if i > 0 && Some(i - 1) == rates {
                    continue;
                }
                let fallback = if i == 0 { r.style } else { Normal };
                let style = column_style(label, text, fallback);
                let name = matches!(label, "Process" | "App" | "Interface");
                if name && style != Dim {
                    let body = text.trim_start_matches([' ', '└']);
                    let lead = &text[..text.len() - body.len()];
                    let end = c.fit(x, y, n, lead, p.faint, false);
                    let tone = mix(p.app(body), p.muted, if idle { 0.6 } else { 0. });
                    c.fit(end, y, (x + n).saturating_sub(end), body, tone, on);
                    continue;
                }
                if label == "State"
                    && let Some((kind, state)) = text.split_once(' ')
                {
                    let end = c.put(x, y, kind, p.muted) + 1;
                    let tone = if state == "listen" { p.rx } else { p.muted };
                    c.fit(end, y, (x + n).saturating_sub(end), state, tone, false);
                    continue;
                }
                let still = t.keys.len() > 2 && numeric(label) && quiet(text);
                let shown = match label {
                    _ if still && matches!(label, "Drops" | "Errors" | "Nice") => text,
                    _ if still => "-",
                    "CPU" | "GPU" => text.trim_end_matches('%'),
                    _ => text.trim_end_matches("/s"),
                };
                let tone = match label {
                    "CPU" => {
                        let load = text.trim_end_matches('%').parse::<f64>();
                        let load = load.ok().filter(|v| v.is_finite()).unwrap_or(0.);
                        let heat = p.heat(load / 100.);
                        if n >= 14 {
                            let key = format!("pid {}", r.pid.unwrap_or(0));
                            v.bar(c, (x, y, n - 7), &key, load / 100., heat);
                        }
                        if load < 1. { p.muted } else { heat }
                    }
                    "Memory" if !text.ends_with(['G', 'T']) => p.muted,
                    _ if still => p.faint,
                    _ => p.tone(style),
                };
                let pad = if numeric(label) {
                    n.saturating_sub(width(shown))
                } else {
                    0
                };
                c.fit(x + pad, y, n - pad, shown, tone, on && i == 0);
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
        assert_eq!(column_at(&app.table(), 80, 4), Some(0));
    }

    #[test]
    fn header_letters_and_clicks_target_the_same_sortable_columns() {
        let mut app = app();
        for (page, tab) in (0..=2)
            .map(|i| (PROCESSES, i))
            .chain((1..=5).map(|i| (NETWORK, i)))
        {
            app.change(page, tab);
            let t = app.table();
            let plain = draw(&app, &t, 109);
            let header = plain.lines().nth(3).unwrap();
            for (i, label) in t.headings.iter().enumerate() {
                let x = width(header.split_once(label).unwrap().0);
                let expected = Some(i);
                assert_eq!(column_at(&t, 109, x), expected);
                if let Some(i) = expected {
                    let key = t.keys[i];
                    assert!(label.contains(key));
                    assert!(!"HLGJKjkhlgztcqfids/?:!,".contains(key));
                    assert_eq!(columns::shortcut(tabs(page)[tab], key), Some(i));
                }
            }
            assert_eq!(column_at(&t, 109, 1), None);
            assert_eq!(column_at(&t, 109, 109), None);
        }
    }

    #[test]
    fn sorting_uses_exact_values_and_keeps_missing_last() {
        let mut app = app();
        app.change(PROCESSES, 0);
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
        app.change(PROCESSES, 0);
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
        for (label, value) in [("PID", "1234567"), ("CPU", "5.2"), ("State", "R")] {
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
        t.sort = Some((2, true));
        assert!(draw(&app, &t, 80).contains("▴CPU"));
    }
}
