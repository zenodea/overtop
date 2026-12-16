//! Sort the underlying process measurements, not the rounded strings in the table.
use super::*;
use std::cmp::Ordering;

pub(super) fn keys(tab: usize) -> &'static [char] {
    match tab {
        // prOcess, pId, cPu, raM, Gpu, Up, Access, useR, statE
        0 => &['o', 'i', 'p', 'm', 'g', 'u', 'a', 'r', 'e'],
        // eXecutable, couNt. Groups have no individual user or state.
        1 => &['x', 'n', 'p', 'm', 'g', 'u', 'a'],
        // prOcess, pId, Read, Write, Down, Up, threAds, Nice
        3 => &['o', 'i', 'r', 'w', 'd', 'u', 'a', 'n'],
        _ => &[], // Tree preserves parent/child order.
    }
}

pub(super) fn shortcut(tab: usize, key: char) -> Option<usize> {
    keys(tab).iter().position(|&k| k == key)
}

pub(super) fn descending(tab: usize, col: usize) -> bool {
    matches!((tab, col), (0, 2..=5) | (1, 1..=5) | (3, 2..=6))
}

#[derive(Clone, Copy, PartialEq, PartialOrd)]
pub(super) enum Number {
    Integer(u64),
    Priority(i32),
    Percent(f64),
}

// Capture only the selected measurement while the aggregate is still available.
pub(super) fn number(p: &Process, count: Option<usize>, tab: usize, col: usize) -> Option<Number> {
    use Number::*;
    Some(match (tab, col) {
        (1, 1) => Integer(count? as u64),
        (0 | 3, 1) => Integer(p.pid.into()),
        (0 | 1, 2) => Percent(p.cpu.filter(|v| v.is_finite())?),
        (0 | 1, 3) => Integer(p.ram),
        (0 | 1, 4) => Percent(p.gpu.filter(|v| v.is_finite())?),
        (0 | 1 | 3, 5) => Integer(p.tx_bps?),
        (3, 2) => Integer(p.read_bps?),
        (3, 3) => Integer(p.write_bps?),
        (3, 4) => Integer(p.rx_bps?),
        (3, 6) => Integer(p.threads.into()),
        (3, 7) => Priority(p.nice),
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

pub(super) fn order(t: &mut Table, tab: usize, col: usize, reverse: bool) {
    if col >= keys(tab).len() {
        return;
    }
    let desc = descending(tab, col) ^ reverse;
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
    fn io_and_group_keys_keep_signed_and_integer_precision() {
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
            assert!(number(&a, None, 3, col) < number(&b, None, 3, col));
        }
        assert!(number(&a, Some(2), 1, 1) < number(&b, Some(10), 1, 1));
    }
}
