//! Sort the underlying process measurements, not the rounded strings in the table.
use super::*;
use std::cmp::Ordering;

pub(super) fn keys(kind: &str) -> &'static [char] {
    match kind {
        // Process, pId, Cpu, Memory, gpU, Rx, Tx, Devices, usEr, State
        "Processes" | "Tree" => &['P', 'I', 'C', 'M', 'U', 'R', 'T', 'D', 'e', 'S'],
        // Process, pId, thrEads, Nice, Read, Write, rX, Tx
        "I/O" => &['P', 'I', 'e', 'N', 'R', 'W', 'x', 'T'],
        // App, addRess, State, Pid, agE, Rx, Tx
        "Listeners" => &['A', 'r', 'S', 'P', 'e', 'R', 'T'],
        // Interface, receiVed, Sent, Drops, Errors, Rx, Tx
        "Interfaces" => &['I', 'v', 'S', 'D', 'E', 'R', 'T'],
        "Packets" => &['I', 'R', 'T', 'D', 'E'],
        // hOst, Apps, Sockets
        "Hosts" => &['o', 'A', 'S'],
        "Diagnostics" => &['D', 'V'],
        _ => &[],
    }
}

/// The column a section is sorted by until another one is picked.
pub(super) fn first(kind: &str) -> usize {
    match kind {
        "Processes" | "Hosts" => 2,
        "I/O" => 4,
        "Interfaces" => 5,
        "Tree" | "Packets" => 1,
        _ => 0,
    }
}

pub(super) fn shortcut(kind: &str, key: char) -> Option<usize> {
    keys(kind).iter().position(|&k| k == key)
}

pub(super) fn descending(kind: &str, col: usize) -> bool {
    match kind {
        "Processes" | "Tree" => matches!(col, 2..=6),
        "I/O" => matches!(col, 2 | 4..=7),
        "Listeners" => matches!(col, 4..=6),
        "Interfaces" | "Packets" => col > 0,
        "Hosts" => col == 2,
        _ => false,
    }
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
        ("I/O", 2) => Integer(p.threads.into()),
        ("I/O", 3) => Priority(p.nice),
        ("I/O", 4) => Integer(p.read_bps?),
        ("I/O", 5) => Integer(p.write_bps?),
        ("I/O", 6) | ("Processes" | "Tree", 5) => Integer(p.rx_bps?),
        ("I/O", 7) | ("Processes" | "Tree", 6) => Integer(p.tx_bps?),
        ("Processes" | "Tree", 2) => Percent(p.cpu.filter(|v| v.is_finite())?),
        ("Processes" | "Tree", 3) => Integer(p.ram),
        ("Processes" | "Tree", 4) => Percent(p.gpu.filter(|v| v.is_finite())?),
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
        "" | "—" | "-" => None,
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
        for col in [3, 4] {
            assert!(number(&a, "I/O", col) < number(&b, "I/O", col));
        }
    }
}
