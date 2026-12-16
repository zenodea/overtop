//! Sort the underlying process measurements, not the rounded strings in the table.
use super::*;
use std::cmp::Ordering;

pub(super) fn keys(kind: &str) -> &'static [char] {
    match kind {
        // Process, pId, Cpu, Memory, gpU, Tx, Devices, usEr, State
        "Processes" => &['P', 'I', 'C', 'M', 'U', 'T', 'D', 'e', 'S'],
        // Process, pId, Read, Write, rX, Tx, thrEads, Nice
        "I/O" => &['P', 'I', 'R', 'W', 'x', 'T', 'e', 'N'],
        _ => &[], // Tree preserves parent/child order.
    }
}

pub(super) fn shortcut(kind: &str, key: char) -> Option<usize> {
    keys(kind).iter().position(|&k| k == key)
}

pub(super) fn descending(kind: &str, col: usize) -> bool {
    matches!((kind, col), ("Processes", 2..=5) | ("I/O", 2..=6))
}

#[derive(Clone, Copy, PartialEq, PartialOrd)]
pub(super) enum Number {
    Integer(u64),
    Priority(i32),
    Percent(f64),
}

// Capture only the selected measurement while the aggregate is still available.
pub(super) fn number(p: &Process, kind: &str, col: usize) -> Option<Number> {
    use Number::*;
    Some(match (kind, col) {
        (_, 1) => Integer(p.pid.into()),
        (_, 5) => Integer(p.tx_bps?),
        ("Processes", 2) => Percent(p.cpu.filter(|v| v.is_finite())?),
        ("Processes", 3) => Integer(p.ram),
        ("Processes", 4) => Percent(p.gpu.filter(|v| v.is_finite())?),
        ("I/O", 2) => Integer(p.read_bps?),
        ("I/O", 3) => Integer(p.write_bps?),
        ("I/O", 4) => Integer(p.rx_bps?),
        ("I/O", 6) => Integer(p.threads.into()),
        ("I/O", 7) => Priority(p.nice),
        _ => return None,
    })
}

fn compare<T: PartialOrd>(a: Option<T>, b: Option<T>, desc: bool) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) => {
            let cmp = a.partial_cmp(&b).unwrap_or(Ordering::Equal);
            if desc { cmp.reverse() } else { cmp }
        }
        // Missing observations stay below real values (including zero) in both directions.
        (a, b) => b.is_some().cmp(&a.is_some()),
    }
}

fn text(row: &Row, col: usize) -> Option<&str> {
    match row.cells[col].as_str() {
        "" | "—" => None,
        value => Some(value),
    }
}

pub(super) fn order(t: &mut Table, kind: &str, col: usize, reverse: bool) {
    if col >= keys(kind).len() {
        return;
    }
    let desc = descending(kind, col) ^ reverse;
    let numeric = table::numeric(t.headings[col]);
    t.rows.sort_by(|a, b| {
        let cmp = if numeric {
            compare(a.sort_value, b.sort_value, desc)
        } else {
            compare(text(a, col), text(b, col), desc)
        };
        cmp.then_with(|| a.pid.cmp(&b.pid))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn io_keys_keep_signed_and_integer_precision() {
        let a = Process {
            nice: -10,
            read_bps: Some(u64::MAX - 1),
            ..Default::default()
        };
        let b = Process {
            nice: -2,
            read_bps: Some(u64::MAX),
            ..Default::default()
        };
        for col in [2, 7] {
            assert!(number(&a, "I/O", col) < number(&b, "I/O", col));
        }
    }
}
