use super::unix;
use std::io;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Home,
    End,
    Tab,
    BackTab,
    Esc,
    Enter,
    Backspace,
    Ctrl(char),
    // The mouse, always with the column and row it is on.
    ScrollUp(usize, usize),
    ScrollDown(usize, usize),
    ScrollLeft(usize, usize),
    ScrollRight(usize, usize),
    Click(usize, usize),
    Drag(usize, usize),
}

#[derive(Default)]
pub(super) struct Input {
    bytes: Vec<u8>,
    escape: Option<Instant>,
    pasting: bool,
    /// Colour reports from the terminal, without their escape bytes.
    pub(super) replies: Vec<String>,
}

impl Input {
    pub(super) fn poll(&mut self, timeout: Duration) -> io::Result<Option<Key>> {
        let started = Instant::now();
        let mut received = false;
        loop {
            if unix::interrupted() {
                return Ok(Some(Key::Ctrl('c')));
            }
            if let Some(key) = self.next() {
                return Ok(Some(key));
            }
            let mut wait = timeout.saturating_sub(started.elapsed());
            if !self.pasting && self.bytes.first() == Some(&27) {
                // Distinguish Escape from a split arrow sequence, even for short polls.
                let elapsed = self.escape.get_or_insert_with(Instant::now).elapsed();
                let remaining = Duration::from_millis(35).saturating_sub(elapsed);
                if remaining.is_zero() {
                    self.escape = None;
                    // A report that never finished is not a key press.
                    let key = (!self.bytes.starts_with(b"\x1b]") || self.bytes.len() == 2)
                        .then_some(Key::Esc);
                    self.bytes.clear();
                    return Ok(key);
                }
                wait = wait.min(remaining);
            }
            if received && wait.is_zero() {
                return Ok(None);
            }
            let mut buf = [0; 512];
            let n = unix::receive(wait, &mut buf)?;
            self.bytes.extend_from_slice(&buf[..n]);
            received = true;
        }
    }

    fn next(&mut self) -> Option<Key> {
        loop {
            // Do not execute clipboard contents as dashboard commands. Keep enough
            // of an unfinished paste to recognize a terminator crossing two reads.
            const END: &[u8] = b"\x1b[201~";
            if self.pasting {
                if let Some(pos) = self.bytes.windows(END.len()).position(|w| w == END) {
                    self.bytes.drain(..pos + END.len());
                    self.pasting = false;
                    continue;
                }
                self.bytes
                    .drain(..self.bytes.len().saturating_sub(END.len() - 1));
                return None;
            }
            let (count, key) = decode(&self.bytes)?;
            self.escape = None;
            self.pasting = &self.bytes[..count] == b"\x1b[200~";
            if let Some(report) = self.bytes[..count].strip_prefix(b"\x1b]") {
                let text = String::from_utf8_lossy(report);
                self.replies
                    .push(text.trim_end_matches(['\x07', '\x1b', '\\']).into());
            }
            self.bytes.drain(..count);
            if key.is_some() {
                return key;
            }
        }
    }
}

// None is incomplete. Unknown or malformed events consume bytes but produce no key.
fn decode(bytes: &[u8]) -> Option<(usize, Option<Key>)> {
    use Key::*;
    let first = *bytes.first()?;
    let key = match first {
        27 if matches!(*bytes.get(1)?, b'[' | b'O') => {
            let end = bytes[2..].iter().position(|b| !(0x20..=0x3f).contains(b));
            let Some(end) = end else {
                return (bytes.len() > 64).then_some((bytes.len(), None));
            };
            if !(0x40..=0x7e).contains(&bytes[end + 2]) {
                // Keep a control key (e.g. Ctrl-C) following a truncated sequence.
                return Some((end + 2, None));
            }
            let count = end + 3;
            return Some((count, sequence(&bytes[2..count])));
        }
        // A report starts with a number. Anything else is Alt-] and means nothing here.
        27 if *bytes.get(1)? == b']' => {
            if !bytes.get(2)?.is_ascii_digit() {
                return Some((2, None));
            }
            return match bytes[2..].iter().position(|b| *b < 32).map(|i| i + 2) {
                Some(end) if bytes[end] == 7 => Some((end + 1, None)),
                Some(end) if bytes[end] == 27 => (*bytes.get(end + 1)? == b'\\')
                    .then_some((end + 2, None))
                    .or(Some((end, None))),
                Some(end) => Some((end, None)), // cut short by a control key
                None => (bytes.len() > 256).then_some((bytes.len(), None)),
            };
        }
        27 => Esc,
        8 | 127 => Backspace,
        9 => Tab,
        10 | 13 => Enter,
        1..=26 => Ctrl((first + b'a' - 1) as char),
        32..=126 => Char(first as char),
        0xc2..=0xf4 => {
            let count = first.leading_ones() as usize;
            let prefix = &bytes[..count.min(bytes.len())];
            let s = match std::str::from_utf8(prefix) {
                Ok(s) => s,
                Err(e) if e.error_len().is_none() => return None,
                Err(_) => return Some((1, None)),
            };
            let c = s.chars().next()?;
            return Some((count, (!super::control(c)).then_some(Char(c))));
        }
        _ => return Some((1, None)),
    };
    Some((1, Some(key)))
}

fn sequence(seq: &[u8]) -> Option<Key> {
    use Key::*;
    Some(match seq {
        b"A" => Up,
        b"B" => Down,
        b"C" => Right,
        b"D" => Left,
        b"H" | b"1~" | b"7~" => Home,
        b"F" | b"4~" | b"8~" => End,
        b"5~" => PageUp,
        b"6~" => PageDown,
        b"Z" => BackTab,
        [b'<', mouse @ .., b'M'] => {
            let mut parts = std::str::from_utf8(mouse).ok()?.split(';');
            let what = match parts.next()? {
                "0" => Click,
                "32" => Drag,
                "64" => ScrollUp,
                "65" => ScrollDown,
                "66" => ScrollLeft,
                "67" => ScrollRight,
                _ => return None,
            };
            let mut place = || parts.next()?.parse::<usize>().ok()?.checked_sub(1);
            what(place()?, place()?)
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::{Input, Key::*};

    #[test]
    fn split_and_coalesced_keys() {
        let mut input = Input::default();
        input.bytes.extend_from_slice(b"\x1b[");
        assert_eq!(input.next(), None);
        input.bytes.extend_from_slice(b"5~\x1bOA\x1b[Z\x03\xc3");
        for key in [PageUp, Up, BackTab, Ctrl('c')] {
            assert_eq!(input.next(), Some(key));
        }
        assert_eq!(input.next(), None);
        input.bytes.extend_from_slice(b"\xa9\t\r\x7f");
        for key in [Char('é'), Tab, Enter, Backspace] {
            assert_eq!(input.next(), Some(key));
        }
    }

    #[test]
    fn truncated_sequences_do_not_swallow_interrupts() {
        let mut input = Input::default();
        input.bytes.extend_from_slice(b"\x1b[1;\x03\xf0\x03");
        assert_eq!(input.next(), Some(Ctrl('c')));
        assert_eq!(input.next(), Some(Ctrl('c')));
    }

    #[test]
    fn colour_reports_never_become_keys() {
        let mut input = Input::default();
        input.bytes.extend_from_slice(
            b"j\x1b]11;rgb:1616/1616/1616\x1b\\k\x1b]4;1;rgb:ee/53/96\x07\x1b]4;2",
        );
        for key in [Some(Char('j')), Some(Char('k')), None] {
            assert_eq!(input.next(), key);
        }
        assert_eq!(input.replies, ["11;rgb:1616/1616/1616", "4;1;rgb:ee/53/96"]);
        input.bytes.extend_from_slice(b";rgb:1/2/3\x07q");
        assert_eq!(input.next(), Some(Char('q')));
        input.bytes.extend_from_slice(b"\x1b]q\x1b]11;rgb\x03");
        assert_eq!(input.next(), Some(Char('q')));
        assert_eq!(input.next(), Some(Ctrl('c')));
    }

    #[test]
    fn wheel_clicks_and_paste() {
        let mut input = Input::default();
        input
            .bytes
            .extend_from_slice(b"\x1b[<0;1;1M\x1b[<65;2;1M\x1b[200~q\r\x1b[20");
        assert_eq!(input.next(), Some(Click(0, 0)));
        assert_eq!(input.next(), Some(ScrollDown(1, 0)));
        assert_eq!(input.next(), None);
        input
            .bytes
            .extend_from_slice(b"1~\x1b[<64;2;1M\x1b[<32;3;1M\x1b[<35;3;1M");
        assert_eq!(input.next(), Some(ScrollUp(1, 0)));
        assert_eq!(input.next(), Some(Drag(2, 0)));
        input
            .bytes
            .extend_from_slice(b"\x1b[<0;12;6m\x1b[<0;0;1M\x1b[<0;45;7M");
        assert_eq!(input.next(), Some(Click(44, 6)));
        assert_eq!(input.next(), None);
    }
}
