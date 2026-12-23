//! Timeline statistics are separate from point-in-time snapshots. Each resolution
//! sees the original ticks, not averages of differently sized windows.
use super::*;
use crate::model::{record, traffic_rate};

record!(GraphStats {
    count: u32,
    min: f64,
    mean: f64,
    max: f64,
    peak_at: i64,
});
record!(GraphBucket {
    at: i64,
    last: i64,
    cpu: GraphStats,
    net: GraphStats,
});

impl GraphBucket {
    fn checked(bytes: &[u8]) -> Option<Self> {
        let b = Self::decode(bytes)?;
        if b.at > b.last || b.at.abs_diff(b.last) > 910 {
            return None;
        }
        for s in [&b.cpu, &b.net] {
            if s.count > 0
                && !((b.at..=b.last).contains(&s.peak_at)
                    && (0.0..=s.mean).contains(&s.min)
                    && s.mean <= s.max
                    && s.max.is_finite())
            {
                return None;
            }
        }
        Some(b)
    }
}

impl GraphStats {
    fn add(&mut self, at: i64, value: Option<f64>) {
        let Some(v) = value.filter(|v| v.is_finite() && *v >= 0.) else {
            return;
        };
        if self.count == 0 || v > self.max {
            self.max = v;
            self.peak_at = at;
        }
        self.min = if self.count == 0 { v } else { self.min.min(v) };
        self.count = self.count.saturating_add(1);
        self.mean += (v - self.mean) / f64::from(self.count);
    }
}

impl Store {
    pub(super) fn record_graph(&self, s: &Snapshot, anchor: i64) -> Result<(), String> {
        // Shutdown can repeat an unsaved tick, now with a full snapshot.
        if anchor == s.at
            && self
                .db
                .query(
                    "SELECT data FROM graph_buckets ORDER BY at DESC,span DESC LIMIT 1",
                    &[],
                )?
                .next_blob()?
                .and_then(GraphBucket::checked)
                .is_some_and(|b| b.last == s.at)
        {
            return Ok(());
        }
        let net = traffic_rate(s);
        // An observation belongs to the preceding full snapshot. Link the wider
        // windows to the first such snapshot, which survives the thinning pass.
        for (span, age) in [(0, DAY), (60, 7 * DAY), (900, i64::MAX)] {
            let start = anchor.saturating_sub(anchor.rem_euclid(span.max(1)));
            let Some(at) = self.sample_time(start, anchor, false)? else {
                continue;
            };
            let mut bucket = self
                .db
                .query(
                    "SELECT data FROM graph_buckets WHERE at=? AND span=?",
                    &[Int(at), Int(span)],
                )?
                .next_blob()?
                .and_then(GraphBucket::checked);
            if bucket.as_ref().is_some_and(|b| b.last >= s.at) {
                continue;
            }
            // The anchor may predate the upgrade. Only claim ticks we recorded.
            let b = bucket.get_or_insert_with(|| GraphBucket {
                at: s.at,
                ..Default::default()
            });
            b.last = s.at;
            b.cpu.add(s.at, s.hardware.cpu);
            b.net.add(s.at, net);
            self.db.exec(
                "INSERT INTO graph_buckets(at,span,expires,data) VALUES(?,?,?,?)
                 ON CONFLICT(at,span) DO UPDATE SET data=excluded.data",
                &[
                    Int(at),
                    Int(span),
                    Int(at.saturating_add(age)),
                    Blob(&b.encode()),
                ],
            )?;
        }
        self.db
            .exec("DELETE FROM graph_buckets WHERE expires < ?", &[Int(s.at)])
    }

    pub(crate) fn graph_buckets(&self, since: i64, until: i64) -> Result<Vec<GraphBucket>, String> {
        // A read-only dashboard can open history from before this table existed.
        if self
            .db
            .number("SELECT 1 FROM sqlite_master WHERE type='table' AND name='graph_buckets'")?
            .is_none()
        {
            return Ok(Vec::new());
        }
        // Peaks can follow their snapshot by a whole window plus a partial tick.
        let mut rows = self.db.query(
            "SELECT data FROM graph_buckets WHERE at BETWEEN ? AND ? ORDER BY at,span",
            &[Int(since.saturating_sub(910)), Int(until)],
        )?;
        let mut out: Vec<GraphBucket> = Vec::new();
        while let Some(bytes) = rows.next_blob()? {
            let Some(b) = GraphBucket::checked(bytes) else {
                continue;
            };
            if b.last < since || b.last > until {
                continue;
            }
            // Use the finest surviving resolution. After an upgrade, several
            // anchors can point to windows beginning on the same first tick.
            match out.last_mut() {
                Some(prev) if prev.at == b.at => {
                    if b.last < prev.last {
                        *prev = b;
                    }
                }
                _ => out.push(b),
            }
        }
        Ok(out)
    }
}
