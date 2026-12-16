//! The on-disk snapshot format is versioned as a whole, independent of JSON presentation.
use std::fmt::Write;

pub trait Value: Sized {
    fn write(&self, buf: &mut Vec<u8>);
    fn read(buf: &mut &[u8]) -> Option<Self>;
    fn json(&self) -> String;
    fn encode(&self) -> Vec<u8> {
        let mut out = b"OVL1".to_vec();
        self.write(&mut out);
        out
    }
    fn decode(bytes: &[u8]) -> Option<Self> {
        let mut rest = bytes.strip_prefix(b"OVL1")?;
        let obj = Self::read(&mut rest)?;
        rest.is_empty().then_some(obj)
    }
}
macro_rules! scalar {
    ($($t:ty),*) => { $(impl Value for $t {
        fn write(&self, buf: &mut Vec<u8>) { buf.extend(self.to_le_bytes()); }
        fn read(buf: &mut &[u8]) -> Option<Self> {
            Some(Self::from_le_bytes(buf.split_off(..size_of::<Self>())?.try_into().ok()?))
        }
        fn json(&self) -> String {
            if (*self as f64).is_finite() { self.to_string() } else { "null".into() }
        }
    })* };
}
scalar!(u32, u64, i32, i64, f64);
impl<T: Value> Value for Option<T> {
    fn write(&self, buf: &mut Vec<u8>) {
        buf.push(self.is_some() as u8);
        if let Some(value) = self {
            value.write(buf);
        }
    }
    fn read(buf: &mut &[u8]) -> Option<Self> {
        match buf.split_off_first()? {
            0 => Some(None),
            1 => Some(Some(T::read(buf)?)),
            _ => None,
        }
    }
    fn json(&self) -> String {
        self.as_ref().map_or_else(|| "null".into(), T::json)
    }
}
impl<T: Value> Value for Vec<T> {
    fn write(&self, buf: &mut Vec<u8>) {
        (self.len() as u32).write(buf);
        for v in self {
            v.write(buf);
        }
    }
    fn read(buf: &mut &[u8]) -> Option<Self> {
        let n = u32::read(buf)?;
        if n as usize > buf.len() || n > 1_000_000 {
            return None;
        }
        (0..n).map(|_| T::read(buf)).collect()
    }
    fn json(&self) -> String {
        format!(
            "[{}]",
            self.iter().map(T::json).collect::<Vec<_>>().join(",")
        )
    }
}
impl Value for String {
    fn write(&self, buf: &mut Vec<u8>) {
        (self.len() as u32).write(buf);
        buf.extend(self.as_bytes());
    }
    fn read(buf: &mut &[u8]) -> Option<Self> {
        let n = u32::read(buf)? as usize;
        Some(std::str::from_utf8(buf.split_off(..n)?).ok()?.to_owned())
    }
    fn json(&self) -> String {
        quote(self)
    }
}
pub fn quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\\' | '"' => {
                out.push('\\');
                out.push(c);
            }
            c if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::*;
    #[test]
    fn round_trip() {
        let s = Snapshot {
            at: 1234,
            processes: vec![Process {
                name: "テスト\n\"\x1b".into(),
                pid: 32,
                cpu: Some(42.5),
                ..Process::default()
            }],
            ..Snapshot::default()
        };
        let b = s.encode();
        assert_eq!(Snapshot::decode(&b), Some(s.clone()));
        assert!(s.json().contains("テスト\\u000a\\\"\\u001b"));
        for i in 0..b.len() {
            assert!(Snapshot::decode(&b[..i]).is_none());
        }
    }
}
