//! Socket counter deltas are per collector interval. Never integrate a rate across
//! the much larger, variable gaps between retained snapshots.
use super::*;
use crate::model::{Connection, Destination, Peer};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};

fn scope(remote: &str) -> Option<&'static str> {
    let addr = remote.parse::<SocketAddr>().ok()?;
    let ip = addr.ip().to_canonical();
    if addr.port() == 0 || ip.is_unspecified() {
        return None;
    }
    Some(match ip {
        _ if ip.is_loopback() => "loopback",
        _ if ip.is_multicast() => "multicast",
        IpAddr::V4(v) if v.is_private() => "private",
        IpAddr::V6(v) if v.is_unique_local() => "private",
        IpAddr::V4(v) if v.is_link_local() => "link-local",
        IpAddr::V6(v) if v.is_unicast_link_local() => "link-local",
        IpAddr::V4(v) if v.octets()[0] == 100 && (64..128).contains(&v.octets()[1]) => "shared",
        _ => "other",
    })
}

impl DestinationTick {
    pub(crate) fn new(at: i64, last: i64, interval: u64) -> Self {
        let continuous =
            last > 0 && at > last && at.abs_diff(last) <= interval.saturating_mul(3).max(10);
        Self {
            at,
            previous: continuous.then_some(last),
            peers: vec![],
        }
    }

    pub(crate) fn observe(
        &mut self,
        c: &Connection,
        current: Option<[u64; 2]>,
        prior: Option<[u64; 2]>,
    ) {
        if matches!(c.state.as_str(), "LISTEN" | "UNCONN") || scope(&c.remote).is_none() {
            return;
        }
        let [rx_bytes, tx_bytes] = [0, 1].map(|i| {
            self.previous?;
            current?[i].checked_sub(prior?[i])
        });
        self.peers.push(Peer {
            app: c.app.clone(),
            protocol: c.protocol.clone(),
            remote: c.remote.clone(),
            since: c.since,
            rx_bytes,
            tx_bytes,
        });
    }
}

impl Store {
    pub(crate) fn destinations(
        &self,
        since: i64,
        until: i64,
        query: &str,
        limit: usize,
    ) -> Result<Vec<Destination>, String> {
        let has_ticks = self
            .db
            .number(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name='destination_samples'",
            )?
            .is_some();
        // One read view. Old snapshots still establish presence, but not byte counts.
        let sql = if has_ticks {
            "SELECT data,1,at FROM destination_samples WHERE at BETWEEN ?1 AND ?2
             UNION ALL SELECT data,0,at FROM snapshots AS s WHERE at BETWEEN ?1 AND ?2
             AND NOT EXISTS (SELECT 1 FROM destination_samples d WHERE d.at=s.at) ORDER BY at"
        } else {
            "SELECT data,0,at FROM snapshots WHERE at BETWEEN ? AND ? ORDER BY at"
        };
        let mut rows = self.db.query(sql, &[Int(since), Int(until)])?;
        let mut groups = HashMap::new();
        let query = query.to_lowercase();
        while let Some((tag, blob)) = rows.next_tagged_blob()? {
            let raw = compression::unpack(blob)?;
            let tick = if tag == 1 {
                DestinationTick::decode(&raw).ok_or("invalid destination record")?
            } else {
                let s = Snapshot::decode(&raw).ok_or("invalid snapshot record")?;
                let mut tick = DestinationTick {
                    at: s.at,
                    ..Default::default()
                };
                for c in &s.connections {
                    tick.observe(c, None, None);
                }
                tick
            };
            let counters = tick.previous.is_some_and(|at| since <= at && at < tick.at);
            for p in tick.peers {
                let Some(scope) = scope(&p.remote) else {
                    continue;
                };
                if !query.is_empty()
                    && ![&p.app, &p.protocol, &p.remote, scope]
                        .iter()
                        .any(|s| s.to_lowercase().contains(&query))
                {
                    continue;
                }
                let key = (p.app, p.protocol, p.remote);
                let row = groups
                    .entry(key)
                    .or_insert_with_key(|(app, protocol, remote)| Destination {
                        app: app.clone(),
                        protocol: protocol.clone(),
                        remote: remote.clone(),
                        scope: scope.into(),
                        first_seen: tick.at,
                        ..Default::default()
                    });
                if row.samples == 0 || row.last_seen != tick.at {
                    row.samples += 1;
                }
                row.last_seen = tick.at;
                row.observations += 1;
                row.first_sightings += u64::from(p.since == tick.at);
                if counters {
                    for (delta, total, count) in [
                        (p.rx_bytes, &mut row.rx_bytes, &mut row.rx_observations),
                        (p.tx_bytes, &mut row.tx_bytes, &mut row.tx_observations),
                    ] {
                        if let Some(delta) = delta {
                            *total = Some(
                                total
                                    .unwrap_or(0)
                                    .checked_add(delta)
                                    .ok_or("destination byte total overflow")?,
                            );
                            *count += 1;
                        }
                    }
                }
                if groups.len() > 100_000 {
                    return Err("too many destinations; narrow --since or --query".into());
                }
            }
        }
        let mut out: Vec<_> = groups.into_values().collect();
        out.sort_unstable_by(|a, b| {
            b.tx_bytes
                .cmp(&a.tx_bytes)
                .then(b.rx_bytes.cmp(&a.rx_bytes))
                .then(b.last_seen.cmp(&a.last_seen))
                .then((&a.app, &a.protocol, &a.remote).cmp(&(&b.app, &b.protocol, &b.remote)))
        });
        out.truncate(limit);
        Ok(out)
    }
}

#[cfg(test)]
#[test]
fn address_scopes_and_unusable_peers() {
    for (addr, expected) in [
        ("127.0.0.2:1", "loopback"),
        ("[::1]:2", "loopback"),
        ("[::ffff:192.168.4.5]:53", "private"),
        ("[fd00::1]:53", "private"),
        ("169.254.1.2:5", "link-local"),
        ("[fe80::1]:6", "link-local"),
        ("100.127.0.5:5", "shared"),
        ("[ff02::1]:7", "multicast"),
        ("203.0.113.1:80", "other"),
    ] {
        assert_eq!(scope(addr), Some(expected));
    }
    for addr in ["bad", "0.0.0.0:50", "[::]:3", "127.0.0.1:0"] {
        assert_eq!(scope(addr), None);
    }
}
