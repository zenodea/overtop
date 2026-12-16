use super::*;

// Cell positions are in display columns, never byte offsets.
type Line = Vec<(usize, String, Style)>;
const LABEL: usize = 16;

fn field(lines: &mut Vec<Line>, n: usize, Fact(label, value, tone): &Fact) {
    let short = width(label) < LABEL;
    if !short {
        for s in wrap(label, n) {
            lines.push(vec![(0, s, Dim)]);
        }
    }
    let start = if short { LABEL } else { 2 };
    for (i, s) in wrap(value, n - start).into_iter().enumerate() {
        let mut row = vec![(start, s, *tone)];
        if i == 0 && short {
            row.push((0, label.clone(), Dim));
        }
        lines.push(row);
    }
}

impl Dialog {
    fn layout(&self, n: usize) -> Vec<Line> {
        let mut lines = vec![];
        let half = (n + 3) / 2;
        for item in &self.blocks {
            match item {
                Block::Section(text) => {
                    let start = width(text) + 1;
                    lines.push(vec![
                        (0, (*text).into(), Bold),
                        (start, "─".repeat(n.saturating_sub(start)), Dim),
                    ]);
                }
                Block::Field(f) => field(&mut lines, n, f),
                Block::Pair(a, b) => {
                    let second = (LABEL + width(&a.1) + 3).max(half);
                    let col = second + width(&b.0) + 2;
                    if width(&a.0) < LABEL && col + width(&b.1) <= n {
                        lines.push(vec![
                            (0, a.0.clone(), Dim),
                            (LABEL, a.1.clone(), a.2),
                            (second, b.0.clone(), Dim),
                            (col, b.1.clone(), b.2),
                        ]);
                    } else {
                        field(&mut lines, n, a);
                        field(&mut lines, n, b);
                    }
                }
                Block::Endpoints(local, remote) => {
                    if width(local).max(width(remote)) + 3 <= n / 2 {
                        let right = n / 2 + 3;
                        lines.push(vec![
                            (0, "Local".into(), Blue),
                            (right, "Remote".into(), Purple),
                        ]);
                        lines.push(vec![
                            (0, local.clone(), Bold),
                            (n / 2, "↔".into(), Dim),
                            (right, remote.clone(), Bold),
                        ]);
                    } else {
                        field(&mut lines, n, &fact("Local", local, Blue));
                        field(&mut lines, n, &fact("Remote", remote, Purple));
                    }
                }
                Block::Trend(Fact(k, v, tone), graph) => {
                    let len = width(graph).min(n - 28);
                    let end: String = graph
                        .chars()
                        .skip(graph.chars().count().saturating_sub(len))
                        .collect();
                    lines.push(vec![
                        (0, k.clone(), *tone),
                        (LABEL, v.clone(), Bold),
                        (n - len, end, *tone),
                    ]);
                }
            }
        }
        lines
    }

    /// The rows it would like, heading included.
    pub(in crate::ui) fn tall(&self, w: usize) -> usize {
        let (columns, n) = columns(w);
        self.layout(n).len().div_ceil(columns) + 1
    }

    /// Docked below the page. Wide windows read it in two columns.
    pub(in crate::ui) fn draw(&mut self, v: &View, c: &mut Canvas, y: usize, h: usize) {
        let (p, w) = (palette(), v.main(c.w));
        let (columns, n) = columns(w);
        let badge = clip(&self.badge, w / 3);
        let note = format!("{badge}   {}", self.time);
        let room = w.saturating_sub(width(&note) + width(&self.kind) + 9);
        let mut body = self.layout(n);
        let title = if width(&self.title) > room {
            let full = wrap(&self.title, n).into_iter();
            body.splice(0..0, full.map(|s| vec![(0, s, Bold)]));
            format!("{}…", clip(&self.title, room.saturating_sub(1)))
        } else {
            self.title.clone()
        };
        v.section(c, 0, y, w, &title, &note);
        c.put(3 + width(&title), y, &format!("{} ", self.kind), p.muted);
        c.ink(w - width(&note), y, &badge, p.tone(self.tone), true);
        let rows = h.saturating_sub(1);
        self.max_scroll = body.len().saturating_sub(columns * rows);
        self.scroll = self.scroll.min(self.max_scroll);
        for (i, row) in body
            .iter()
            .skip(self.scroll)
            .take(columns * rows)
            .enumerate()
        {
            let x = 2 + i / rows * (n + 3);
            for (offset, text, style) in row {
                c.put(x + offset, y + 1 + i % rows, text, *style);
            }
        }
        if self.max_scroll > 0 && rows > 0 {
            let thumb = (rows * columns * rows / body.len()).max(1);
            let at = (rows - thumb) * self.scroll / self.max_scroll;
            for i in 0..rows {
                let (bar, tone) = if (at..at + thumb).contains(&i) {
                    ("┃", p.accent)
                } else {
                    ("│", p.faint)
                };
                c.put(w - 1, y + 1 + i, bar, tone);
            }
        }
    }
}

fn columns(w: usize) -> (usize, usize) {
    if w >= 100 {
        (2, (w - 7) / 2)
    } else {
        (1, w - 4)
    }
}
