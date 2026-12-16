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
                    let start = width(text) + 3;
                    lines.push(vec![
                        (0, "▎".into(), Accent),
                        (2, (*text).into(), Bold),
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

    pub(in crate::ui) fn highlight(&self, c: &mut Canvas, t: f64) {
        let (x, y, height) = self.rail;
        let amount = t * t * (3. - 2. * t);
        for i in 0..(amount * height as f64).ceil() as usize {
            c.put(x, y + i, "┃", Accent);
        }
    }

    pub(in crate::ui) fn draw(&mut self, c: &mut Canvas, w: usize, h: usize) {
        let outer = (w - 6).min(84);
        let left = (w - outer) / 2;
        let n = outer - 6;
        let badge = clip(&self.badge, n.saturating_sub(12));
        let title_width = n - width(&badge) - 2;
        let mut body = self.layout(n);
        let title = if width(&self.title) > title_width {
            body.splice(
                0..0,
                wrap(&self.title, n).into_iter().map(|s| vec![(0, s, Bold)]),
            );
            "Details"
        } else {
            &self.title
        };
        let rows = body.len().min(h - 9);
        let height = rows + 5;
        let top = (h - 2 - height) / 2;
        let x = left + 3;
        self.rail = (left, top + 1, height - 2);
        c.dim();
        let blank = " ".repeat(outer + 2);
        for y in top..top + height {
            c.put(left - 1, y, &blank, Normal);
        }
        frame(c, left, top, outer, height, &self.kind);
        let stamp = format!(" {} ", self.time);
        if !self.time.is_empty() && width(&stamp) + width(&self.kind) + 8 < outer {
            c.put(left + outer - width(&stamp) - 2, top, &stamp, Dim);
        }
        line(c, x, top + 1, title_width, title, Bold);
        c.put(x + n - width(&badge), top + 1, &badge, self.tone);
        self.max_scroll = body.len() - rows;
        self.scroll = self.scroll.min(self.max_scroll);
        for (i, row) in body.iter().skip(self.scroll).take(rows).enumerate() {
            for (offset, text, style) in row {
                c.put(x + offset, top + 3 + i, text, *style);
            }
        }
        let y = top + height - 1;
        c.put(x, y, " Esc close ", Dim);
        if let Some(limit) = std::num::NonZeroUsize::new(self.max_scroll) {
            let counter = format!(
                " ↑↓ {}–{} / {} ",
                self.scroll + 1,
                self.scroll + rows,
                body.len()
            );
            c.put(x + n - width(&counter), y, &counter, Accent);
            let thumb = (rows * rows / body.len()).max(1);
            let y = top + 3 + (rows - thumb) * self.scroll / limit;
            for i in 0..thumb {
                c.put(left + outer - 1, y + i, "┃", Accent);
            }
        }
    }
}
