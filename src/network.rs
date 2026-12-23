//! Linux network namespace telemetry. No traffic capture, DNS, or IP connections.
use crate::model::*;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader};
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

mod diag;
#[cfg(test)]
mod tests;
const LIMIT: usize = 16_384; // per procfs table

#[derive(Clone, Copy)]
struct Bytes {
    rx: u64,
    tx: u64,
}

fn rate(now: u64, before: u64, elapsed: f64) -> Option<u64> {
    let delta = now.checked_sub(before)?;
    (elapsed > 0.0).then(|| (delta as f64 / elapsed).round() as u64)
}

#[derive(PartialEq, Eq, Hash)]
struct Socket {
    protocol: &'static str,
    local: SocketAddr,
    remote: SocketAddr,
    inode: u32,
}

struct Seen {
    since: i64,
    bytes: Option<Bytes>,
    owner: Option<(u32, i64)>,
}

#[derive(Default)]
pub struct Collector {
    pub(crate) destinations: DestinationTick,
    sampled: Option<Instant>,
    interfaces: HashMap<String, Interface>,
    sockets: HashMap<Socket, Seen>,
}

impl Collector {
    pub fn sample(&mut self, s: &mut Snapshot, cfg: &Settings, _events: &mut Vec<Event>) {
        if !cfg.network {
            *self = Self::default();
            s.source("Network", "disabled", "Network monitoring is off");
            return;
        }
        let now = Instant::now();
        let elapsed = self
            .sampled
            .replace(now)
            .map_or(0.0, |t| (now - t).as_secs_f64());
        self.destinations = DestinationTick::new(s.at, self.destinations.at, cfg.interval);
        self.interfaces(s, elapsed, cfg.detailed);
        self.sockets(s, elapsed, cfg.detailed);
        if cfg.detailed {
            packet_counters(s);
        } else {
            s.source(
                "Packet counters",
                "disabled",
                "Detailed network diagnostics are off",
            );
        }
    }

    fn interfaces(&mut self, s: &mut Snapshot, elapsed: f64, detailed: bool) {
        let previous = std::mem::take(&mut self.interfaces);
        let result = table("dev", 2, |line| {
            let mut entry = interface(line)?;
            if let Some(old) = previous.get(&entry.name) {
                entry.rx_bps = rate(entry.rx, old.rx, elapsed);
                entry.tx_bps = rate(entry.tx, old.tx, elapsed);
                if detailed {
                    packet_deltas(&entry, old, elapsed, &mut s.system);
                }
            }
            self.interfaces.insert(entry.name.clone(), entry.clone());
            s.interfaces.push(entry);
            Some(())
        });
        match result {
            Ok(()) => s.source(
                "Interfaces",
                "ok",
                "/proc/net/dev · bytes, packets, errors and drops",
            ),
            Err(e) => s.source(
                "Interfaces",
                if self.interfaces.is_empty() {
                    "unavailable"
                } else {
                    "partial"
                },
                format!("/proc/net/dev: {e}"),
            ),
        }
    }

    fn sockets(&mut self, s: &mut Snapshot, elapsed: f64, detailed: bool) {
        let mut rows = Vec::new();
        let mut gaps = Vec::new();
        for (file, protocol) in [
            ("tcp", "TCP"),
            ("tcp6", "TCP"),
            ("udp", "UDP"),
            ("udp6", "UDP"),
        ] {
            if let Err(e) = table(file, 1, |line| {
                rows.push(socket(line, protocol)?);
                Some(())
            }) {
                gaps.push(format!("{file}: {e}"));
            }
        }
        if gaps.is_empty() {
            s.source(
                "Sockets",
                "ok",
                "Local TCP and UDP · IPv4 + IPv6 · current network namespace",
            );
        } else {
            let state = if gaps.len() == 4 && rows.is_empty() {
                "unavailable"
            } else {
                "partial"
            };
            s.source("Sockets", state, gaps.join("; "));
        }

        let mut totals = HashMap::new();
        let mut stats = detailed.then(diag::Stats::default);
        let mut errors = Vec::new();
        for v6 in [false, true] {
            if let Err(e) = diag::collect(v6, &mut totals, &mut stats) {
                errors.push(format!("IPv{}: {e}", if v6 { 6 } else { 4 }));
            }
        }
        if let Some(stats) = stats {
            stats.emit(&mut s.system);
        }
        let (owners, timed_out) = owners(&s.processes);
        for process in &mut s.processes {
            process.rx_bps = None;
            process.tx_bps = None;
        }
        let previous = std::mem::take(&mut self.sockets);
        let mut missing_owners = 0;
        let mut missing_bytes = 0;
        for (key, state) in rows {
            let bytes = if key.protocol == "TCP" && state == "ESTABLISHED" {
                let bytes = totals.get(&key.inode).copied();
                missing_bytes += usize::from(bytes.is_none());
                bytes
            } else {
                None
            };
            let owner = owners
                .get(&key.inode)
                .copied()
                .flatten()
                .map(|index| &mut s.processes[index]);
            if key.inode != 0 && owner.is_none() {
                missing_owners += 1;
            }
            let (connection, seen) =
                observe(&key, state, previous.get(&key), bytes, owner, s.at, elapsed);
            let counters = |b: Bytes| [b.rx, b.tx];
            let before = previous.get(&key).filter(|old| old.owner == seen.owner);
            self.destinations.observe(
                &connection,
                bytes.map(counters),
                before.and_then(|old| old.bytes).map(counters),
            );
            self.sockets.insert(key, seen);
            s.connections.push(connection);
        }
        let state = if missing_owners == 0 && !timed_out {
            "ok"
        } else {
            "partial"
        };
        let note = if timed_out { "scan timed out; " } else { "" };
        s.source("Socket owners", state, format!("/proc/PID/fd · {note}{missing_owners} unresolved (permissions, shared or closed); kernel-only sockets have no PID"));
        let state = if errors.len() == 2 && totals.is_empty() {
            "unavailable"
        } else if !errors.is_empty() || missing_bytes != 0 {
            "partial"
        } else {
            "ok"
        };
        if missing_bytes > 0 {
            errors.push(format!("{missing_bytes} TCP counters unavailable"));
        }
        errors.push("TCP_INFO · established sockets seen twice; process rates sum attributed TCP only, not UDP or short-lived flows".into());
        s.source("TCP rates", state, errors.join("; "));
    }
}

fn observe(
    key: &Socket,
    state: &str,
    previous: Option<&Seen>,
    bytes: Option<Bytes>,
    owner: Option<&mut Process>,
    at: i64,
    elapsed: f64,
) -> (Connection, Seen) {
    let seen = Seen {
        since: previous.map_or(at, |old| old.since),
        bytes,
        owner: owner.as_ref().map(|p| (p.pid, p.start)),
    };
    let mut conn = Connection {
        protocol: key.protocol.into(),
        local: key.local.to_string(),
        remote: key.remote.to_string(),
        state: state.into(),
        since: seen.since,
        ..Connection::default()
    };
    if let (Some(now), Some(old)) = (bytes, previous.and_then(|p| p.bytes)) {
        conn.rx_bps = rate(now.rx, old.rx, elapsed);
        conn.tx_bps = rate(now.tx, old.tx, elapsed);
    }
    if let Some(p) = owner {
        conn.pid = Some(p.pid);
        conn.app = p.name.clone();
        // A socket can be inherited or transferred between processes.
        if previous.is_some_and(|old| old.owner == seen.owner) {
            if let Some(rx) = conn.rx_bps {
                p.rx_bps = Some(p.rx_bps.unwrap_or(0).saturating_add(rx));
            }
            if let Some(tx) = conn.tx_bps {
                p.tx_bps = Some(p.tx_bps.unwrap_or(0).saturating_add(tx));
            }
        }
    }
    (conn, seen)
}

fn owners(processes: &[Process]) -> (HashMap<u32, Option<usize>>, bool) {
    let deadline = Instant::now() + Duration::from_millis(150);
    let mut map = HashMap::new();
    for (index, p) in processes.iter().enumerate() {
        if Instant::now() >= deadline {
            return (map, true);
        }
        let Ok(fds) = fs::read_dir(format!("/proc/{}/fd", p.pid)) else {
            continue;
        };
        for fd in fds.flatten() {
            if Instant::now() >= deadline {
                return (map, true);
            }
            let Ok(path) = fs::read_link(fd.path()) else {
                continue;
            };
            let Some(inode) = path
                .to_str()
                .and_then(|s| s.strip_prefix("socket:["))
                .and_then(|s| s.strip_suffix(']'))
                .and_then(|s| s.parse::<u32>().ok())
            else {
                continue;
            };
            let entry = map.entry(inode).or_insert(Some(index));
            if *entry != Some(index) {
                *entry = None; // Don't double-count or choose an arbitrary shared owner.
            }
        }
    }
    (map, false)
}

fn table(file: &str, skip: usize, mut visit: impl FnMut(&str) -> Option<()>) -> io::Result<()> {
    let file = File::open(format!("/proc/net/{file}"))?;
    let mut malformed = false;
    for (i, line) in BufReader::new(file).lines().skip(skip).enumerate() {
        if i == LIMIT {
            return Err(io::Error::other("table truncated at 16384 rows"));
        }
        malformed |= visit(&line?).is_none();
    }
    if malformed {
        Err(io::Error::other("malformed rows skipped"))
    } else {
        Ok(())
    }
}

fn interface(line: &str) -> Option<Interface> {
    let (name, fields) = line.rsplit_once(':')?;
    let mut fields = fields.split_ascii_whitespace();
    let rx = fields.next()?.parse().ok()?;
    let rx_packets = fields.next()?.parse().ok()?;
    let errors: u64 = fields.next()?.parse().ok()?;
    let drops: u64 = fields.next()?.parse().ok()?;
    Some(Interface {
        name: name.trim().into(),
        rx,
        rx_packets,
        tx: fields.nth(4)?.parse().ok()?,
        tx_packets: fields.next()?.parse().ok()?,
        errors: errors.saturating_add(fields.next()?.parse().ok()?),
        drops: drops.saturating_add(fields.next()?.parse().ok()?),
        ..Interface::default()
    })
}

fn endpoint(field: &str) -> Option<SocketAddr> {
    let (ip, port) = field.split_once(':')?;
    // procfs prints each 32-bit address word in host byte order, even on IPv6.
    let mut bytes = [0u8; 16];
    if !ip.is_ascii() || !matches!(ip.len(), 8 | 32) {
        return None;
    }
    for i in (0..ip.len()).step_by(8) {
        let word = u32::from_str_radix(&ip[i..i + 8], 16).ok()?;
        bytes[i / 2..i / 2 + 4].copy_from_slice(&word.to_ne_bytes());
    }
    let addr = if ip.len() == 8 {
        IpAddr::from([bytes[0], bytes[1], bytes[2], bytes[3]])
    } else {
        IpAddr::from(bytes)
    };
    Some(SocketAddr::new(addr, u16::from_str_radix(port, 16).ok()?))
}

fn socket(line: &str, protocol: &'static str) -> Option<(Socket, &'static str)> {
    let mut fields = line.split_ascii_whitespace();
    let local = endpoint(fields.nth(1)?)?;
    let remote = endpoint(fields.next()?)?;
    let state = match fields.next()? {
        "01" => "ESTABLISHED",
        "02" => "SYN_SENT",
        "03" => "SYN_RECV",
        "04" => "FIN_WAIT1",
        "05" => "FIN_WAIT2",
        "06" => "TIME_WAIT",
        "07" if protocol == "UDP" => "UNCONN",
        "07" => "CLOSE",
        "08" => "CLOSE_WAIT",
        "09" => "LAST_ACK",
        "0A" => "LISTEN",
        "0B" => "CLOSING",
        "0C" => "NEW_SYN_RECV",
        "0D" => "BOUND_INACTIVE",
        _ => "UNKNOWN",
    };
    let inode = fields.nth(5)?.parse().ok()?;
    Some((
        Socket {
            protocol,
            local,
            remote,
            inode,
        },
        state,
    ))
}

fn packet_deltas(now: &Interface, old: &Interface, elapsed: f64, metrics: &mut Vec<Metric>) {
    if elapsed <= 0.0 {
        return;
    }
    for (dir, packets, bytes) in [
        (
            "RX",
            now.rx_packets.checked_sub(old.rx_packets),
            now.rx.checked_sub(old.rx),
        ),
        (
            "TX",
            now.tx_packets.checked_sub(old.tx_packets),
            now.tx.checked_sub(old.tx),
        ),
    ] {
        // A counter reset invalidates this direction's interval.
        let (Some(packets), Some(bytes)) = (packets, bytes) else {
            continue;
        };
        metrics.push(Metric {
            name: format!("Network · {} {dir} packets/s", now.name),
            value: format!("{:.2}", packets as f64 / elapsed),
        });
        if packets != 0 {
            metrics.push(Metric {
                name: format!("Network · {} {dir} mean B/pkt", now.name),
                value: format!("{:.1}", bytes as f64 / packets as f64),
            });
        }
    }
}

fn packet_counters(s: &mut Snapshot) {
    let mut errors = Vec::new();
    for path in ["/proc/net/snmp", "/proc/net/snmp6"] {
        match fs::read_to_string(path) {
            Ok(text) => {
                let start = s.system.len();
                counters(&text, &mut s.system);
                if s.system.len() == start {
                    errors.push(format!("{path}: no counters"));
                }
            }
            Err(e) => errors.push(format!("{path}: {e}")),
        }
    }
    let state = ["ok", "partial", "unavailable"][errors.len()];
    errors.push("Cumulative protocol counts; interface deltas per interval; established TCP smoothed RTT, send MSS and lifetime retransmits when available. No packet capture".into());
    s.source("Packet counters", state, errors.join("; "));
}

fn counters(text: &str, metrics: &mut Vec<Metric>) {
    let mut lines = text.lines();
    let mut add = |name: &str, value: &str| {
        let name = match name {
            "IpInReceives" => "IPv4 packets received",
            "IpInDiscards" => "IPv4 inbound discards",
            "IpOutRequests" => "IPv4 outbound requests",
            "IpOutDiscards" => "IPv4 outbound discards",
            "Ip6InReceives" => "IPv6 packets received",
            "Ip6InDiscards" => "IPv6 inbound discards",
            "Ip6OutRequests" => "IPv6 outbound requests",
            "Ip6OutDiscards" => "IPv6 outbound discards",
            "TcpInSegs" => "TCP segments received",
            "TcpOutSegs" => "TCP segments sent",
            "TcpRetransSegs" => "TCP retransmitted segments",
            "TcpInErrs" => "TCP inbound errors",
            "TcpOutRsts" => "TCP resets sent",
            "UdpInDatagrams" => "UDPv4 datagrams received",
            "UdpOutDatagrams" => "UDPv4 datagrams sent",
            "UdpInErrors" => "UDPv4 inbound errors",
            "UdpNoPorts" => "UDPv4 closed port drops",
            "Udp6InDatagrams" => "UDPv6 datagrams received",
            "Udp6OutDatagrams" => "UDPv6 datagrams sent",
            "Udp6InErrors" => "UDPv6 inbound errors",
            "Udp6NoPorts" => "UDPv6 closed port drops",
            "IcmpInMsgs" => "ICMPv4 messages received",
            "IcmpOutMsgs" => "ICMPv4 messages sent",
            "Icmp6InMsgs" => "ICMPv6 messages received",
            "Icmp6OutMsgs" => "ICMPv6 messages sent",
            _ => return,
        };
        if value.parse::<u64>().is_ok() {
            metrics.push(Metric {
                name: format!("Network · {name}"),
                value: value.into(),
            });
        }
    };
    while let Some(line) = lines.next() {
        if let Some((proto, header)) = line.split_once(':') {
            let Some((label, values)) = lines.next().and_then(|l| l.split_once(':')) else {
                break;
            };
            if proto == label {
                for (key, value) in header
                    .split_ascii_whitespace()
                    .zip(values.split_ascii_whitespace())
                {
                    add(&format!("{proto}{key}"), value);
                }
            }
        } else {
            let mut fields = line.split_ascii_whitespace();
            if let (Some(key), Some(value)) = (fields.next(), fields.next()) {
                add(key, value);
            }
        }
    }
}
