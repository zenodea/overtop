use super::*;
use crate::terminal::{clip, width};

fn fit(s: &str, n: usize) -> String {
    if width(s) <= n {
        s.into()
    } else if n < 3 {
        clip(s, n)
    } else {
        format!("{}…", clip(s, n - 1))
    }
}
fn line(c: &mut Canvas, x: usize, y: usize, n: usize, text: &str, style: Style) {
    c.put(x, y, &fit(text, n), style);
}
fn frame(c: &mut Canvas, x: usize, y: usize, w: usize, h: usize, title: &str) {
    if w < 5 || h < 2 {
        return;
    }
    let hr = "─".repeat(w - 2);
    c.put(x, y, &format!("╭{hr}╮"), Dim);
    c.put(x, y + h - 1, &format!("╰{hr}╯"), Dim);
    for row in y + 1..y + h - 1 {
        c.put(x, row, "│", Dim);
        c.put(x + w - 1, row, "│", Dim);
    }
    line(c, x + 2, y, w - 4, &format!(" {title} "), Bold);
}
fn spark(values: &[Option<f64>], n: usize, fixed: Option<f64>) -> String {
    const SCALE: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let v = &values[values.len().saturating_sub(n)..];
    let max = fixed.unwrap_or_else(|| v.iter().flatten().copied().fold(1., f64::max));
    let mut ret = "·".repeat(n.saturating_sub(v.len()));
    for val in v {
        ret.push(val.map_or(' ', |x| {
            SCALE[(x / max * 7.).round().clamp(0., 7.) as usize]
        }));
    }
    ret
}
pub(super) fn chart(
    a: &App,
    n: usize,
    metric: impl Fn(&Snapshot) -> Option<f64>,
    max: Option<f64>,
) -> String {
    let values: Vec<_> = a
        .archive
        .iter()
        .chain(a.frames.iter())
        .filter(|s| s.at <= a.update.snapshot.at)
        .map(metric)
        .collect();
    spark(&values, n, max)
}
fn draw_table(
    c: &mut Canvas,
    t: &Table,
    w: usize,
    top: usize,
    bottom: usize,
    selected: usize,
    title: &str,
) {
    if bottom <= top + 3 {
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
    let mut columns = t.widths.clone();
    let available = w - 6;
    let total: usize = columns.iter().sum();
    if total < available && !columns.is_empty() {
        let which = if t.headings.first() == Some(&"UTC") {
            3
        } else if t.headings.len() < 4 {
            columns.len() - 1
        } else {
            0
        };
        columns[which] += available - total;
    }
    let mut x = 4;
    for (i, &field) in t.headings.iter().enumerate() {
        if x + 3 >= w - 2 {
            break;
        }
        let n = columns[i].min(w - 2 - x);
        line(c, x, top + 1, n.saturating_sub(1), field, Dim);
        x += n;
    }
    for (j, r) in t.rows.iter().skip(start).take(height).enumerate() {
        let y = top + j + 2;
        let active = j + start == sel;
        if active {
            c.put(1, y, &" ".repeat(w - 2), Selected);
            c.put(2, y, "›", Selected);
        }
        let mut x = 4;
        for (i, cell) in r.cells.iter().enumerate() {
            if x + 2 >= w - 2 {
                break;
            }
            let n = if i + 1 == r.cells.len() {
                w - 2 - x
            } else {
                columns[i].min(w - 2 - x)
            };
            let style = if active {
                Selected
            } else if i == 0 || t.headings.get(i) == Some(&"LEVEL") {
                r.style
            } else if cell == "—" {
                Dim
            } else {
                Normal
            };
            line(c, x, y, n.saturating_sub(1), cell, style);
            x += n;
        }
    }
    if count == 0 {
        line(c, 4, top + 2, w - 7, t.empty, Dim);
    }
}
impl App {
    pub(super) fn render(&self, w: usize, h: usize) -> Canvas {
        let mut c = Canvas::new(w, h);
        if w < 52 || h < 13 {
            line(
                &mut c,
                0,
                0,
                w,
                "Overtop · resize to 52 × 13 or larger · q quit",
                Warn,
            );
            return c;
        }
        self.header(&mut c, w);
        let table = self.table();
        let top = if self.page == 0 {
            self.overview(&mut c, w, h)
        } else {
            self.section(&mut c, w)
        };
        let title = match self.page {
            0 | 1 if self.tab != 2 => format!(
                "{}  /  {} ↓",
                if self.page == 0 {
                    "PROCESSES"
                } else {
                    tabs(1)[self.tab]
                },
                SORTS[self.sort]
            ),
            6 => "EVENTS  /  recent window · UTC".into(),
            7 => "FINDINGS  /  Enter for evidence".into(),
            _ => tabs(self.page)[self.tab].to_uppercase(),
        };
        draw_table(&mut c, &table, w, top, h - 2, self.index, &title);
        if let Some(dialog) = &self.dialog {
            draw_dialog(&mut c, w, h, dialog);
        }
        let footer = if self.dialog.is_some() {
            "↑↓ Scroll   Esc Close   q Quit"
        } else if self.page == 8 {
            "↵ Change   Tab Section   ? Help   q Quit"
        } else if self.page == 7 {
            "↵ Inspect   d Dismiss   Tab Level   / Filter   ? Help   q Quit"
        } else if self.page <= 1 {
            "↵ Inspect   s Sort   / Filter   ! Actions   t Time   ? Help   q Quit"
        } else {
            "↵ Inspect   Tab Section   / Filter   t Time   ? Help   q Quit"
        };
        if let Some(prompt) = &self.prompt {
            line(&mut c, 1, h - 2, w - 2, &prompt.label(), Accent);
            line(&mut c, 1, h - 1, w - 2, &format!("› {}▎", self.input), Bold);
        } else {
            let status = if !self.message.is_empty() {
                self.message.clone()
            } else if !self.query.is_empty() {
                format!("Filter: {} · Esc clears", self.query)
            } else if self.mode != Mode::Live {
                "← → Step through samples    L Return to live    Controls disabled".into()
            } else if self.page == 0 {
                "1–9 Pages   Space Freeze   Tab Processes   c Coverage".into()
            } else {
                format!(
                    "{}  /  {}   ·   ← → Sections   ·   c Coverage",
                    PAGES[self.page],
                    tabs(self.page)[self.tab]
                )
            };
            line(
                &mut c,
                1,
                h - 2,
                w - 2,
                &status,
                if !self.message.is_empty() { Warn } else { Dim },
            );
            line(&mut c, 1, h - 1, w - 2, footer, Normal);
        }
        c
    }
    fn header(&self, c: &mut Canvas, w: usize) {
        let s = &self.update.snapshot;
        c.put(1, 0, "◈ OVERTOP", Accent);
        let mode = match self.mode {
            Mode::Past => "◀ HISTORY",
            Mode::Frozen => "Ⅱ FROZEN",
            Mode::Live if !self.error.is_empty() => "! STALE",
            Mode::Live if self.update.persistent => "● HISTORY ON",
            Mode::Live => "● SESSION ONLY",
        };
        let stamp = if w >= 74 || self.mode != Mode::Live {
            timestamp(s.at)
        } else {
            format!("{} UTC", clock(s.at))
        };
        let label = format!("{mode}  {stamp}");
        c.put(
            w.saturating_sub(width(&label) + 1),
            0,
            &label,
            if self.mode == Mode::Live && self.error.is_empty() {
                Good
            } else {
                Warn
            },
        );
        let gaps = s
            .sources
            .iter()
            .filter(|x| matches!(x.state.as_str(), "partial" | "unavailable"))
            .count();
        if w > width(&label) + 41 && gaps > 0 {
            c.put(17, 0, "◐ Partial coverage [c]", Dim);
        }
        let full = w > PAGES.iter().map(|p| p.len() + 4).sum::<usize>();
        let mut x = 1;
        for (i, label) in PAGES.iter().enumerate() {
            let name = if full {
                label
            } else if w >= 63 {
                [
                    "Home", "Proc", "Priv", "Net", "HW", "Sys", "Past", "Find", "Set",
                ][i]
            } else {
                ["O", "P", "C", "N", "H", "S", "T", "D", "⚙"][i]
            };
            let text = format!(" {}{}{} ", i + 1, if full { " " } else { "" }, name);
            c.put(x, 1, &text, if self.page == i { Selected } else { Dim });
            x += width(&text);
        }
        c.put(0, 2, &"─".repeat(w), Dim);
        if !self.error.is_empty() {
            line(c, 1, 2, w - 2, &self.error, Bad);
        }
    }
    fn section(&self, c: &mut Canvas, w: usize) -> usize {
        let mut x = 1;
        let labels = tabs(self.page);
        let total = labels.iter().map(|label| width(label) + 3).sum::<usize>();
        for (i, title) in labels.iter().enumerate() {
            let msg = if total > w && i != self.tab {
                format!(" {} ", clip(title, 3))
            } else {
                format!(" {title} ")
            };
            line(
                c,
                x,
                3,
                w.saturating_sub(x),
                &msg,
                if i == self.tab { Selected } else { Dim },
            );
            x += width(&msg) + 1;
        }
        5
    }
    fn overview(&self, c: &mut Canvas, w: usize, h: usize) -> usize {
        let s = &self.update.snapshot;
        let hw = &s.hardware;
        let stat = [
            ("CPU", pct(hw.cpu), Blue),
            (
                "RAM",
                format!("{}/{}", bytes(hw.ram_used), bytes(hw.ram_total)),
                Purple,
            ),
            ("GPU", pct(hw.gpu), Accent),
            ("↓", rate(total_net(s, false)), Good),
            ("↑", rate(total_net(s, true)), Accent),
        ];
        let mut x = 2;
        let gap = (w.saturating_sub(
            stat.iter()
                .map(|(k, v, _)| width(k) + width(v) + 1)
                .sum::<usize>()
                + 4,
        ) / 4)
            .max(1);
        for (key, value, style) in stat {
            if x + width(key) + width(&value) + 1 > w {
                break;
            }
            c.put(x, 3, key, Dim);
            x += width(key) + 1;
            c.put(x, 3, &value, style);
            x += width(&value) + gap;
        }
        if h < 19 {
            return 5;
        }
        let left = if w >= 78 { (w * 48 / 100).max(38) } else { w };
        let rows = (h - 14).min(7);
        frame(c, 0, 4, left, rows + 2, "PRIVACY  /  observed access");
        for (i, name) in RESOURCES.iter().take(rows).enumerate() {
            let mut active = s.access.iter().filter(|a| a.resource == *name);
            let a = active.next();
            let (desc, style) = if let Some(a) = a {
                let others = active.count();
                let suffix = if others == 0 {
                    String::new()
                } else {
                    format!(" +{others}")
                };
                (
                    format!(
                        "{} · {}{suffix}",
                        a.status,
                        if a.app.is_empty() { "unknown" } else { &a.app }
                    ),
                    Accent,
                )
            } else {
                let (mut state, style) = evidence(s, name);
                if let Some(e) = last_access(&self.update.events, name)
                    && state != "disabled"
                {
                    state = format!("{} ago · {}", age(s.at - e.at), e.app);
                } else if state == "partial" {
                    state = "None seen · partial".into();
                }
                (state, if style == Warn { Dim } else { style })
            };
            c.put(2, 5 + i, if a.is_some() { "●" } else { "○" }, style);
            c.put(4, 5 + i, name, Normal);
            line(c, 18, 5 + i, left - 20, &desc, style);
        }
        if left < w {
            let x = left + 1;
            let n = w - x;
            frame(c, x, 4, n, rows + 2, "ACTIVITY  /  recent samples");
            type Series = (
                &'static str,
                Style,
                fn(&Snapshot) -> Option<f64>,
                Option<f64>,
            );
            let charts: [Series; 5] = [
                ("CPU", Blue, |s| s.hardware.cpu, Some(100.)),
                (
                    "RAM",
                    Purple,
                    |s| {
                        (s.hardware.ram_total > 0).then(|| {
                            s.hardware.ram_used as f64 * 100. / s.hardware.ram_total as f64
                        })
                    },
                    Some(100.),
                ),
                ("GPU", Accent, |s| s.hardware.gpu, Some(100.)),
                (
                    "↓ RX",
                    Good,
                    |s| total_net(s, false).map(|v| v as f64),
                    None,
                ),
                (
                    "↑ TX",
                    Accent,
                    |s| total_net(s, true).map(|v| v as f64),
                    None,
                ),
            ];
            for (i, (label, style, metric, max)) in charts.iter().enumerate() {
                c.put(x + 2, i + 5, label, Dim);
                let value = metric(s);
                let display = if max.is_some() {
                    pct(value)
                } else {
                    rate(value.map(|v| v as u64))
                };
                c.put(x + 8, 5 + i, &chart(self, n - 21, metric, *max), *style);
                c.put(w - 2 - width(&display), 5 + i, &display, *style);
            }
            if rows >= 6 {
                line(
                    c,
                    x + 2,
                    10,
                    n - 4,
                    &format!(
                        "{} tasks  ·  {} sockets",
                        s.processes.len(),
                        s.connections.len()
                    ),
                    Dim,
                );
            }
            if rows >= 7 {
                line(
                    c,
                    x + 2,
                    11,
                    n - 4,
                    &format!(
                        "Up {}  ·  {} findings",
                        age(hw.uptime as i64),
                        self.update
                            .events
                            .iter()
                            .filter(|e| e.kind == "detection" && !self.dismissed.contains(e))
                            .count()
                    ),
                    Normal,
                );
            }
        }
        let mut top = 6 + rows;
        if h >= 25 {
            let lines = (h - 24).min(4);
            let mut recent = self
                .update
                .events
                .iter()
                .filter(|e| {
                    matches!(
                        e.kind.as_str(),
                        "detection" | "privacy" | "monitoring" | "system" | "log"
                    ) && !self.dismissed.contains(e)
                })
                .peekable();
            frame(c, 0, top, w, lines + 2, "RECENT ACTIVITY");
            if recent.peek().is_none() {
                c.put(2, top + 1, "No events in this observation window", Dim);
            }
            for (i, e) in recent.take(lines).enumerate() {
                c.put(2, top + 1 + i, &clock(e.at), Dim);
                line(c, 13, top + 1 + i, 11, &e.kind, color(&e.level));
                line(c, 25, top + 1 + i, w - 27, &e.title, Normal);
            }
            top += lines + 2;
        }
        top
    }
}
fn draw_dialog(c: &mut Canvas, w: usize, h: usize, d: &Dialog) {
    let n = w.saturating_sub(4).min(110);
    let left = (w - n) / 2;
    let mut lines = Vec::new();
    for text in &d.lines {
        let mut buf = String::new();
        let mut len = 0;
        for ch in text.chars().take(3000) {
            let add = width(ch.encode_utf8(&mut [0; 4]));
            if len + add > n - 6 {
                lines.push(std::mem::take(&mut buf));
                len = 0;
            }
            len += add;
            buf.push(ch);
        }
        lines.push(buf);
    }
    let height = (lines.len() + 2).min(h - 5);
    let top = (h - 2 - height) / 2;
    for y in top..top + height {
        c.put(left, y, &" ".repeat(n), Normal);
    }
    frame(c, left, top, n, height, &d.title);
    let start = d.scroll.min(lines.len().saturating_sub(height - 2));
    for (i, text) in lines.iter().skip(start).take(height - 2).enumerate() {
        let style = if !text.is_empty() && text.chars().all(|c| !c.is_lowercase()) {
            Accent
        } else {
            Normal
        };
        line(c, left + 3, top + 1 + i, n - 6, text, style);
    }
    if height < lines.len() + 2 {
        c.put(left + n - 15, top + height - 1, " ↑↓ scroll ", Dim);
    }
}
