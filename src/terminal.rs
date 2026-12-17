//! Cell-based ANSI terminal. Only this module emits escape sequences; all text is untrusted.
mod color;
mod input;
mod unix;

pub use color::{Color, Ink, Palette, mix, palette, rich};
pub use input::Key;
use std::fmt::Write as _;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// What a piece of text means. The palette decides how that looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Style {
    #[default]
    Normal,
    Dim,
    Accent,
    Good,
    Warn,
    Bad,
    Blue,
    Purple,
    Bold,
    Selected,
}

// Keep measuring, clipping and painting on the same glyph boundaries. Replace controls
// (including bidi overrides) even in plain output, never interpreting embedded ANSI.
fn control(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{061c}' | '\u{200b}' | '\u{200e}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

fn glyphs(text: &str) -> impl Iterator<Item = (&str, usize)> {
    let mut chars = text.char_indices().peekable();
    std::iter::from_fn(move || {
        loop {
            let (start, c) = chars.next()?;
            if control(c) {
                return Some(("�", 1));
            }
            let mut cols = unix::columns(c);
            if cols == 0 || modifier(c) {
                continue;
            }
            let mut regional = matches!(c, '🇦'..='🇿');
            let mut join = false;
            while let Some(&(_, next)) = chars.peek() {
                match next {
                    _ if control(next) => break,
                    '\u{fe0f}' | '\u{20e3}' => cols = 2,
                    '\u{200d}' if cols == 2 => join = true,
                    '🇦'..='🇿' if regional => {
                        regional = false;
                        cols = 2;
                    }
                    _ if modifier(next) || unix::columns(next) == 0 => (),
                    _ if join && matches!(next as u32, 0x2600..=0x27ff | 0x1f000..=0x1faff) => {
                        join = false
                    }
                    _ => break,
                }
                chars.next();
            }
            let end = chars.peek().map_or(text.len(), |&(i, _)| i);
            return Some((&text[start..end], cols));
        }
    })
}

fn modifier(c: char) -> bool {
    matches!(c, '\u{fe00}'..='\u{fe0f}' | '🏻'..='🏿')
}

pub fn width(text: &str) -> usize {
    glyphs(text).map(|(_, cols)| cols).sum()
}

pub fn clip(text: &str, mut width: usize) -> String {
    let mut out = String::new();
    for (glyph, cols) in glyphs(text) {
        if cols > width {
            break;
        }
        out.push_str(glyph);
        width -= cols;
    }
    out
}

/// Use the same sanitized glyphs as the cell writer. Never split a wide or joined glyph.
pub(crate) fn wrap(text: &str, cols: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut used = 0;
    for (glyph, n) in glyphs(text) {
        if used + n > cols && used != 0 {
            if glyph != " "
                && let Some(split) = line.rfind(' ').filter(|&i| i > 0)
            {
                let tail = line.split_off(split + 1);
                line.pop();
                lines.push(line);
                line = tail;
                used = width(&line);
            }
            if used + n > cols {
                lines.push(std::mem::take(&mut line));
                used = 0;
            }
            if glyph == " " {
                continue;
            }
        }
        line.push_str(glyph);
        used += n;
    }
    if !line.is_empty() || lines.is_empty() {
        lines.push(line);
    }
    lines
}

// A single string per frame avoids allocating a String per cell. Empty slices mark
// the trailing half of a wide glyph; the initial space is shared by blank cells.
#[derive(Clone, Copy)]
struct Cell {
    start: usize,
    len: usize,
    ink: Ink,
}
const BLANK: Cell = Cell {
    start: 0,
    len: 1,
    ink: Ink::PLAIN,
};

#[derive(Clone)]
pub struct Canvas {
    pub w: usize,
    pub h: usize,
    /// Nothing paints at or below this row.
    pub floor: usize,
    cells: Vec<Cell>,
    text: String,
}

/// Shades only exist when the terminal has told its colours.
#[cfg(test)]
pub fn know_colors() {
    let slots = (0..=color::BG).map(|i| (i, (i * 9, i * 5, 90)));
    color::apply(&slots.collect(), &Default::default());
}

impl Canvas {
    pub fn new(w: usize, h: usize) -> Self {
        Self {
            w,
            h,
            floor: h,
            cells: vec![BLANK; w * h],
            text: " ".into(),
        }
    }

    /// Returns the column after the text.
    pub fn put(&mut self, mut x: usize, y: usize, text: &str, ink: impl Into<Ink>) -> usize {
        if y >= self.h.min(self.floor) || x >= self.w {
            return x;
        }
        let ink = ink.into();
        let row = &mut self.cells[y * self.w..(y + 1) * self.w];
        for (glyph, cols) in glyphs(text) {
            if cols > self.w - x {
                break;
            }
            // Painting either half of a wide glyph must erase its other half too.
            if row[x].len == 0 {
                row[x - 1] = BLANK;
            }
            if x + cols < self.w && row[x + cols].len == 0 {
                row[x + cols] = BLANK;
            }
            let ink = Ink {
                bg: ink.bg.or(row[x].ink.bg),
                ..ink
            };
            row[x] = Cell {
                start: self.text.len(),
                len: glyph.len(),
                ink,
            };
            self.text.push_str(glyph);
            if cols == 2 {
                row[x + 1] = Cell { len: 0, ..row[x] };
            }
            x += cols;
            if x == self.w {
                break;
            }
        }
        x
    }
    pub fn ink(&mut self, x: usize, y: usize, text: &str, fg: Color, bold: bool) -> usize {
        self.put(x, y, text, Ink { bold, ..fg.into() })
    }
    pub fn bold(&mut self, x: usize, y: usize, text: &str, fg: Color) -> usize {
        self.ink(x, y, text, fg, true)
    }
    /// At most `n` columns, ending in an ellipsis if that cuts something off.
    pub fn fit(
        &mut self,
        x: usize,
        y: usize,
        n: usize,
        text: &str,
        fg: Color,
        bold: bool,
    ) -> usize {
        if width(text) <= n {
            self.ink(x, y, text, fg, bold)
        } else if n == 0 {
            x
        } else {
            self.ink(x, y, &format!("{}…", clip(text, n - 1)), fg, bold)
        }
    }
    pub fn right(&mut self, end: usize, y: usize, text: &str, fg: Color) {
        self.put(end.saturating_sub(width(text)), y, text, fg);
    }
    /// Paint a background behind whatever is, or will be, there.
    pub fn fill(&mut self, x: usize, y: usize, n: usize, bg: Color) {
        if y < self.h.min(self.floor) && bg.slot != color::BG && !bg.weak {
            let row = &mut self.cells[y * self.w..(y + 1) * self.w];
            for cell in &mut row[x.min(self.w)..(x + n).min(self.w)] {
                cell.ink.bg = Some(bg);
            }
        }
    }
    pub fn clear(&mut self, x: usize, y: usize, n: usize) {
        if y < self.h.min(self.floor) {
            self.put(x, y, &" ".repeat(n), Ink::PLAIN);
            let row = &mut self.cells[y * self.w..(y + 1) * self.w];
            for cell in &mut row[x.min(self.w)..(x + n).min(self.w)] {
                cell.ink = Ink::PLAIN;
            }
        }
    }

    #[cfg(test)]
    pub fn painted(&self, x: usize, y: usize) -> bool {
        self.cells[y * self.w + x].ink.bg.is_some()
    }

    fn glyph(&self, cell: Cell) -> &str {
        &self.text[cell.start..cell.start + cell.len]
    }

    pub fn plain(&self) -> String {
        let mut out = String::new();
        for y in 0..self.h {
            if y != 0 {
                out.push('\n');
            }
            for &cell in &self.cells[y * self.w..(y + 1) * self.w] {
                out.push_str(self.glyph(cell));
            }
        }
        out
    }

    fn diff(&self, old: Option<&Self>, color: bool) -> String {
        let old = old.filter(|o| o.w == self.w && o.h == self.h);
        let mut out = String::new();
        if old.is_none() {
            out.push_str("\x1b[0m\x1b[2J");
        }
        let mut cursor = None;
        let mut pen = Ink::PLAIN;
        for (i, &cell) in self.cells.iter().enumerate() {
            if cell.len == 0 {
                continue;
            }
            let glyph = self.glyph(cell);
            let (prev, text) = if let Some(canvas) = old {
                let prev = canvas.cells[i];
                (prev.ink, canvas.glyph(prev))
            } else {
                (Ink::PLAIN, " ")
            };
            if cell.ink == prev && glyph == text {
                continue;
            }
            if cursor != Some(i) || i % self.w == 0 {
                let _ = write!(out, "\x1b[{};{}H", i / self.w + 1, i % self.w + 1);
            }
            if pen != cell.ink {
                pen = cell.ink;
                pen.ansi(&mut out, glyph, color);
            }
            out.push_str(glyph);
            let wide = self.cells.get(i + 1).is_some_and(|c| c.len == 0);
            cursor = Some(i + if wide { 2 } else { 1 });
        }
        if pen != Ink::PLAIN {
            out.push_str("\x1b[0m");
        }
        out
    }
}

impl Ink {
    fn ansi(self, out: &mut String, glyph: &str, color: bool) {
        fn paint(out: &mut String, c: Color, base: u8) {
            let _ = match c.slot {
                0..8 => write!(out, ";{}", base + c.slot),
                8..16 => write!(out, ";{}", base + 52 + c.slot),
                color::FG | color::BG => write!(out, ";{}", base + 9),
                _ => write!(out, ";{};2;{};{};{}", base + 8, c.rgb.0, c.rgb.1, c.rgb.2),
            };
        }
        let mut fg = self.fg;
        // On a plain grey selection bar, words turn bright white: readable in any theme.
        if self.bg.is_some_and(|b| b.slot == 8) && (glyph.is_ascii() || fg.slot == 8) {
            fg.slot = 15;
            fg.weak = false;
        }
        out.push_str("\x1b[0");
        if fg.weak || (!color && fg == palette().faint) {
            out.push_str(";2");
        } else if self.bold {
            out.push_str(";1");
        }
        if color {
            if fg.slot != color::FG {
                paint(out, fg, 30);
            }
            if let Some(bg) = self.bg {
                paint(out, bg, 40);
            }
        } else if self.bg == Some(palette().select) {
            out.push_str(";7");
        }
        out.push('m');
    }
}

pub struct Terminal {
    input: input::Input,
    previous: Option<Canvas>,
    color: bool,
    theme: Option<Theme>,
}
/// What is known about the colours, and from whom.
struct Theme {
    files: mpsc::Receiver<color::Files>,
    file: color::Files,
    told: color::Slots,
    asked: Option<Instant>,
    tries: u32,
}

impl Terminal {
    pub fn enter() -> io::Result<Self> {
        unix::enter()?;
        let term = Self {
            input: input::Input::default(),
            previous: None,
            color: false,
            theme: None,
        };
        output("\x1b[?1049h\x1b[?25l\x1b[?7l\x1b[?1002h\x1b[?1006h\x1b[?2004h")?;
        Ok(term)
    }

    /// Take the colours from the terminal and keep following them. `json` may override some.
    pub fn follow_theme(&mut self, json: PathBuf) {
        self.theme = Some(Theme {
            files: color::watch(json),
            file: color::Files::default(),
            told: color::Slots::new(),
            asked: None,
            tries: 0,
        });
    }
    /// Call once per frame. Asks every two seconds, unless the terminal turned out not to know.
    pub fn refresh_theme(&mut self) -> io::Result<()> {
        let Some(t) = &mut self.theme else {
            return Ok(());
        };
        let mut news = false;
        while let Ok(file) = t.files.try_recv() {
            t.file = file;
            news = true;
        }
        for (slot, rgb) in self
            .input
            .replies
            .drain(..)
            .filter_map(|r| color::reply(&r))
        {
            news |= t.told.insert(slot, rgb) != Some(rgb);
        }
        let complete = color::complete(&t.told);
        if news {
            let known = if complete { &t.told } else { &t.file.slots };
            color::apply(known, &t.file.custom);
        }
        let due = t
            .asked
            .is_none_or(|at| at.elapsed() >= Duration::from_secs(2));
        if due && (complete || t.tries < 3) {
            t.asked = Some(Instant::now());
            t.tries += 1;
            output(&color::question())?;
        }
        Ok(())
    }

    pub fn size(&self) -> (usize, usize) {
        unix::size()
    }

    pub fn poll(&mut self, timeout: Duration) -> io::Result<Option<Key>> {
        self.input.poll(timeout)
    }

    pub fn draw(&mut self, canvas: &Canvas, color: bool) -> io::Result<()> {
        let color = color && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty());
        let old = self.previous.as_ref().filter(|_| color == self.color);
        let diff = canvas.diff(old, color);
        if !diff.is_empty() {
            // A synchronized update: the terminal shows whole frames, never half of one.
            output(&format!("\x1b[?2026h{diff}\x1b[?2026l"))?;
            self.previous = Some(canvas.clone());
            self.color = color;
        }
        Ok(())
    }
}

fn output(text: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    out.write_all(text.as_bytes())?;
    out.flush()
}

impl Drop for Terminal {
    fn drop(&mut self) {
        unix::leave();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn width_and_clip_preserve_glyphs() {
        assert_eq!(width("╭─┤▁▄█"), 6);
        assert_eq!(width("a界e\u{301}"), 4);
        assert_eq!(clip("e\u{301}界x", 2), "e\u{301}");
        assert_eq!(width("🇨🇦👩🏽‍💻"), 4);
        assert_eq!(clip("a👩🏽‍💻!", 3), "a👩🏽‍💻");
    }

    #[test]
    fn no_control_codes_or_bidi_overrides_from_untrusted_text() {
        let text = "a\x1b]52;c;data\x07\n\r\u{9b}2J\u{202e}x\0";
        let mut canvas = Canvas::new(width(text), 1);
        canvas.put(0, 0, text, Style::Normal);
        assert_eq!(canvas.plain(), "a�]52;c;data����2J�x�");
        assert_eq!(canvas.plain(), clip(text, 100));
        assert!(!canvas.diff(None, true).contains("\x1b]52"));
    }

    #[test]
    fn clip_and_overwrite_wide_cells() {
        let mut canvas = Canvas::new(5, 2);
        canvas.put(0, 0, "界界界", Style::Normal);
        canvas.put(usize::MAX, 1, "x", Style::Bad);
        canvas.put(0, 2, "x", Style::Bad);
        assert_eq!(canvas.plain(), "界界 \n     ");
        canvas.put(1, 0, "好", Style::Normal);
        canvas.put(1, 1, "界", Style::Normal);
        canvas.put(1, 1, "a", Style::Normal);
        assert_eq!(canvas.plain(), " 好  \n a   ");
        assert_eq!(Canvas::new(0, 1).plain(), "");
    }

    #[test]
    fn diff_only_redraws_changes_and_resets_on_resize() {
        let mut first = Canvas::new(6, 2);
        first.put(0, 1, "kit: 1", Style::Normal);
        let mut next = first.clone();
        assert!(next.diff(Some(&first), true).is_empty());
        next.put(5, 1, "2", Style::Normal);
        assert_eq!(next.diff(Some(&first), true), "\x1b[2;6H2");
        next.put(0, 1, "kit", Style::Selected);
        let mono = next.diff(Some(&first), false);
        assert!(mono.contains("\x1b[0;1;7mkit"));
        assert!(next.diff(Some(&first), true).contains(";100mkit"));
        assert!(
            next.diff(Some(&Canvas::new(4, 1)), true)
                .contains("\x1b[2J")
        );
    }
}
