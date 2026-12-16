use super::*;
use crate::terminal::{clip, width};

pub(super) fn line(c: &mut Canvas, x: usize, y: usize, n: usize, text: &str, style: Style) {
    if width(text) <= n {
        c.put(x, y, text, style);
    } else if n < 3 {
        c.put(x, y, &clip(text, n), style);
    } else {
        c.put(x, y, &format!("{}…", clip(text, n - 1)), style);
    }
}
pub(super) fn frame(c: &mut Canvas, x: usize, y: usize, w: usize, h: usize, title: &str) {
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
pub(super) fn spark(values: &[Option<f64>], n: usize, fixed: Option<f64>) -> String {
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
    let mut values: Vec<_> = a
        .archive
        .iter()
        .chain(a.frames.iter())
        .rev()
        .filter(|s| s.at <= a.update.snapshot.at)
        .take(n)
        .map(metric)
        .collect();
    values.reverse();
    spark(&values, n, max)
}

impl App {
    pub(super) fn render(&mut self, w: usize, h: usize) -> Canvas {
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
        let top = if self.page == 0 {
            self.overview(&mut c, w, h)
        } else {
            self.section(&mut c, w)
        };
        let title = match self.page {
            0 | 1 if self.tab != 2 => format!(
                "{}  /  {} {}",
                if self.page == 0 {
                    "PROCESSES"
                } else {
                    tabs(1)[self.tab]
                },
                SORTS[self.sort],
                if self.sort >= 4 { "↑" } else { "↓" }
            ),
            6 => "EVENTS  /  recent window · UTC".into(),
            7 => "FINDINGS  /  Enter for evidence".into(),
            _ => tabs(self.page)[self.tab].to_uppercase(),
        };
        table::draw_table(&mut c, &self.table(), w, top, h - 2, self.index, &title);
        if let Some(dialog) = &mut self.dialog {
            dialog.draw(&mut c, w, h);
            if !self.error.is_empty() {
                line(&mut c, 1, h - 2, w - 2, &self.error, Bad);
            }
            shortcuts(&mut c, w, h, &[("↑↓", "Scroll"), ("Esc", "Close")]);
        } else if let Some(prompt) = &self.prompt {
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
                if self.message.is_empty() { Dim } else { Warn },
            );
            let keys: &[(&str, &str)] = match self.page {
                8 => &[("↵", "Change"), ("Tab", "Section")],
                7 => &[
                    ("↵", "Inspect"),
                    ("d", "Dismiss"),
                    ("Tab", "Level"),
                    ("/", "Filter"),
                ],
                0 | 1 => &[
                    ("↵", "Inspect"),
                    ("s", "Sort"),
                    ("/", "Filter"),
                    ("!", "Actions"),
                    ("t", "Time"),
                ],
                _ => &[
                    ("↵", "Inspect"),
                    ("Tab", "Section"),
                    ("/", "Filter"),
                    ("t", "Time"),
                ],
            };
            shortcuts(&mut c, w, h, keys);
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
        let x = w.saturating_sub(width(&stamp) + 1);
        let start = x.saturating_sub(width(mode) + 2);
        c.put(
            start,
            0,
            mode,
            if self.mode == Mode::Live && self.error.is_empty() {
                Good
            } else {
                Warn
            },
        );
        c.put(x, 0, &stamp, Normal);
        if start > 40
            && s.sources
                .iter()
                .any(|v| matches!(v.state.as_str(), "partial" | "unavailable"))
        {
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
            c.put(x, 1, &text, if self.page == i { Selected } else { Normal });
            if self.page != i {
                c.put(x + 1, 1, &(i + 1).to_string(), Dim);
            }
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
                if i == self.tab { Accent } else { Dim },
            );
            x += width(&msg) + 1;
        }
        5
    }
    fn overview(&self, c: &mut Canvas, w: usize, h: usize) -> usize {
        let s = &self.update.snapshot;
        let (stat, gap) = motion::stats(s, w);
        let mut x = 2;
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
            for (i, (label, style, metric, max)) in motion::charts().into_iter().enumerate() {
                c.put(x + 2, i + 5, label, Dim);
                let value = metric(s);
                let display = if max.is_some() {
                    pct(value)
                } else {
                    rate(value.map(|v| v as u64))
                };
                c.put(x + 8, 5 + i, &chart(self, n - 21, metric, max), style);
                c.put(w - 2 - width(&display), 5 + i, &display, style);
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
                        age(s.hardware.uptime as i64),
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
fn shortcuts(c: &mut Canvas, w: usize, h: usize, keys: &[(&str, &str)]) {
    let mut x = 1;
    for &(key, name) in keys {
        if x + width(key) + width(name) + 1 > w - 17 {
            break;
        }
        c.put(x, h - 1, key, Accent);
        x += width(key) + 1;
        c.put(x, h - 1, name, Normal);
        x += width(name) + 3;
    }
    c.put(w - 16, h - 1, "?", Accent);
    c.put(w - 14, h - 1, "Help", Normal);
    c.put(w - 8, h - 1, "q", Accent);
    c.put(w - 6, h - 1, "Quit", Normal);
}
