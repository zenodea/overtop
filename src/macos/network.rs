use super::*;
use std::net::{IpAddr, SocketAddr};

#[derive(Default)]
pub(super) struct Network {
    pub(super) destinations: DestinationTick,
    links: HashMap<String, [u64; 2]>,
    sockets: HashMap<Key, (i64, Option<[u64; 2]>)>, // first seen, bytes in and out
}

/// Owner, its start, protocol, local and remote address.
type Key = (u32, i64, &'static str, String, String);

fn interface(row: &str) -> Option<Interface> {
    // -ibnd reports the same interface for every address. Only <Link#> rows are totals;
    // their address column can be blank (loopback, tunnels).
    let fields: Vec<_> = row.split_whitespace().collect();
    if !fields.get(2)?.starts_with("<Link#") || fields.len() < 11 {
        return None;
    }
    let nums: [&str; 8] = fields[fields.len() - 8..].try_into().ok()?;
    let [
        rx_packets,
        rx_errors,
        rx,
        tx_packets,
        tx_errors,
        tx,
        _,
        drops,
    ] = nums.map(|n| n.parse::<u64>().ok());
    Some(Interface {
        name: fields[0].trim_end_matches('*').into(),
        rx: rx?,
        tx: tx?,
        rx_packets: rx_packets?,
        tx_packets: tx_packets?,
        errors: rx_errors?.saturating_add(tx_errors?),
        drops: drops?,
        ..Interface::default()
    })
}

fn endpoint(addr: &str, v6: bool) -> Option<String> {
    let (host, port) = addr.rsplit_once(if v6 { '.' } else { ':' })?;
    let port = if port == "*" {
        0
    } else {
        port.parse::<u16>().ok()?
    };
    let ip = if host == "*" {
        if v6 {
            IpAddr::from([0u16; 8])
        } else {
            IpAddr::from([0u8; 4])
        }
    } else {
        host.split('%').next()?.parse().ok()?
    };
    Some(SocketAddr::new(ip, port).to_string())
}

#[derive(Debug, PartialEq)]
struct Socket {
    pid: u32,
    protocol: &'static str,
    local: String,
    remote: String,
    state: String,
    bytes: Option<[u64; 2]>,
}

const COLUMNS: &str = ",state,bytes_in,bytes_out,";

/// A "name.pid" row, then one row per socket of that process. Count columns from the right:
/// a process name may contain commas. Returns the sockets and whether every row was understood.
fn sockets(out: &str) -> Option<(Vec<Socket>, bool)> {
    let mut lines = out.lines();
    if lines.next()? != COLUMNS {
        return None;
    }
    let (mut all, mut complete, mut owner) = (vec![], true, None);
    for line in lines {
        let mut fields = line.strip_suffix(',').unwrap_or(line).rsplitn(4, ',');
        let [tx, rx, state, name] = std::array::from_fn(|_| fields.next().unwrap_or(""));
        let kind = name.split_once(' ').filter(|(kind, addresses)| {
            addresses.contains("<->")
                && matches!(*kind, "tcp4" | "tcp6" | "udp4" | "udp6" | "quic4" | "quic6")
        });
        let Some((kind, addresses)) = kind else {
            owner = name
                .rsplit_once('.')
                .and_then(|(_, pid)| pid.parse::<u32>().ok());
            complete &= owner.is_some();
            continue;
        };
        let parsed = (|| {
            let v6 = kind.ends_with('6');
            let (local, remote) = addresses.split_once("<->")?;
            let state = match state {
                "" if remote.starts_with('*') => "UNCONN".into(),
                "" => "ESTABLISHED".into(),
                state => upper(state),
            };
            Some(Socket {
                pid: owner?,
                // QUIC runs over UDP, and its UDP socket is not listed separately.
                protocol: if kind.starts_with("tcp") {
                    "TCP"
                } else {
                    "UDP"
                },
                local: endpoint(local, v6)?,
                remote: endpoint(remote, v6)?,
                state,
                bytes: rx.parse().ok().zip(tx.parse().ok()).map(|(r, t)| [r, t]),
            })
        })();
        match parsed {
            Some(socket) => all.push(socket),
            None => complete = false,
        }
    }
    Some((all, complete))
}

/// CloseWait is CLOSE_WAIT elsewhere.
fn upper(state: &str) -> String {
    let mut out = String::new();
    for c in state.chars() {
        if c.is_ascii_uppercase() && !out.is_empty() {
            out.push('_');
        }
        out.push(c.to_ascii_uppercase());
    }
    out.replace("RECEIVED", "RECV")
}

impl Network {
    pub(super) fn sample(&mut self, s: &mut Snapshot, cfg: &Settings, elapsed: Option<f64>) {
        let old = std::mem::take(self);
        if !cfg.network {
            for name in ["Interfaces", "Sockets", "TCP rates", "Packet counters"] {
                s.source(name, "disabled", "Network monitoring off");
            }
            return;
        }
        self.destinations = DestinationTick::new(s.at, old.destinations.at, cfg.interval);
        let mut missing_links = false;
        if let Ok(out) = output("/usr/sbin/netstat", &["-ibnd"]) {
            for line in out.lines().filter(|line| line.contains("<Link#")) {
                let Some(mut i) = interface(line) else {
                    missing_links = true;
                    continue;
                };
                if let Some(prev) = old.links.get(&i.name) {
                    i.rx_bps = rate(i.rx, prev[0], elapsed);
                    i.tx_bps = rate(i.tx, prev[1], elapsed);
                }
                self.links.insert(i.name.clone(), [i.rx, i.tx]);
                if cfg.detailed {
                    s.system.push(Metric {
                        name: format!("Network · {}", i.name),
                        value: format!(
                            "{} packets in / {} out · {} errors · {} drops",
                            i.rx_packets, i.tx_packets, i.errors, i.drops
                        ),
                    });
                }
                s.interfaces.push(i);
            }
        }
        let state = if self.links.is_empty() {
            "unavailable"
        } else if missing_links {
            "partial"
        } else {
            "ok"
        };
        s.source("Interfaces", state, "netstat link counters");
        s.source(
            "Packet counters",
            if cfg.detailed { state } else { "disabled" },
            "Per-interface packet totals only; no packets captured",
        );

        // Not netstat: macOS gives it an empty socket list when a program like this one starts it.
        let listed = output(
            "/usr/bin/nettop",
            &["-L", "1", "-n", "-x", "-J", "state,bytes_in,bytes_out"],
        )
        .and_then(|out| sockets(&out).ok_or("nettop: unknown output format".into()));
        let (found, complete) = match listed {
            Ok(listed) => listed,
            Err(e) => {
                s.source("Sockets", "unavailable", e);
                s.source("TCP rates", "unavailable", "No socket list");
                return;
            }
        };
        let mut owners: HashMap<_, _> = s.processes.iter_mut().map(|p| (p.pid, p)).collect();
        // One process can hold several sockets with the same addresses, such as *:5353.
        let mut merged: HashMap<Key, Socket> = HashMap::new();
        for socket in found {
            // Sockets that are not bound yet are not listeners.
            if socket.state == "UNCONN" && socket.local.ends_with(":0") {
                continue;
            }
            let key = (
                socket.pid,
                owners.get(&socket.pid).map_or(0, |p| p.start),
                socket.protocol,
                socket.local.clone(),
                socket.remote.clone(),
            );
            if let Some(same) = merged.get_mut(&key) {
                if let Some([rx, tx]) = socket.bytes {
                    let [r, t] = same.bytes.unwrap_or_default();
                    same.bytes = Some([r.saturating_add(rx), t.saturating_add(tx)]);
                }
            } else {
                merged.insert(key, socket);
            }
        }
        for (key, socket) in merged {
            let prev = old.sockets.get(&key);
            let since = prev.map_or(s.at, |prev| prev.0);
            let before = prev.and_then(|prev| prev.1);
            let [rx_bps, tx_bps] = [0, 1].map(|i| rate(socket.bytes?[i], before?[i], elapsed));
            let mut app = String::new();
            if let Some(p) = owners.get_mut(&socket.pid) {
                app.clone_from(&p.name);
                for (total, bps) in [(&mut p.rx_bps, rx_bps), (&mut p.tx_bps, tx_bps)] {
                    if let Some(bps) = bps {
                        *total = Some(total.unwrap_or(0).saturating_add(bps));
                    }
                }
            }
            self.sockets.insert(key, (since, socket.bytes));
            let connection = Connection {
                protocol: socket.protocol.into(),
                local: socket.local,
                remote: socket.remote,
                state: socket.state,
                pid: Some(socket.pid),
                app,
                rx_bps,
                tx_bps,
                since,
            };
            self.destinations.observe(&connection, socket.bytes, before);
            s.connections.push(connection);
        }
        s.connections
            .sort_by(|a, b| (a.pid, &a.local, &a.remote).cmp(&(b.pid, &b.local, &b.remote)));
        s.source(
            "Sockets",
            if complete { "ok" } else { "partial" },
            "nettop; one owner per socket, closed connections (TIME_WAIT) not listed",
        );
        s.source(
            "TCP rates",
            "partial",
            "nettop byte counters, UDP included; only sockets seen across samples, short flows missed",
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn darwin_link_rows() {
        let lo = interface("lo0 16384 <Link#1> 8 0 450 8 0 450 0 0").unwrap();
        assert_eq!((lo.rx, lo.tx), (450, 450));
        let eth = interface("en0* 1500 <Link#4> ff:ff:ff:ff:ff:ff 1 2 3 4 5 6 7 8").unwrap();
        assert_eq!(
            (eth.name.as_str(), eth.rx, eth.tx, eth.errors, eth.drops),
            ("en0", 3, 6, 7, 8)
        );
        assert!(interface("lo0 16384 127 127.0.0.1 8 - 450 8 - 450 - -").is_none());
        assert_eq!(rate(120, 20, Some(2.)), Some(50));
        assert_eq!(rate(100, 120, Some(2.)), None);
    }
    #[test]
    fn nettop_rows() {
        let out = "\
,state,bytes_in,bytes_out,
odd, name.v2.987,,400,9999,
tcp6 2001:db8::1.1337<->2001:db8::2.443,Established,400,9999,
tcp6 fe80::1%en0.8021<->*.*,Listen,,,
tcp4 10.0.0.1:50000<->10.0.0.2:443,CloseWait,1,2,
adb.12,,0,99,
udp4 *:5353<->*:*,,0,99,
quic4 10.0.0.1:51698<->10.0.0.3:443,,5,6,
";
        let (all, complete) = sockets(out).unwrap();
        assert!(complete);
        let rows: Vec<_> = all
            .iter()
            .map(|s| (s.pid, s.protocol, &*s.local, &*s.remote, &*s.state, s.bytes))
            .collect();
        assert_eq!(
            rows,
            [
                (
                    987,
                    "TCP",
                    "[2001:db8::1]:1337",
                    "[2001:db8::2]:443",
                    "ESTABLISHED",
                    Some([400, 9999])
                ),
                (987, "TCP", "[fe80::1]:8021", "[::]:0", "LISTEN", None),
                (
                    987,
                    "TCP",
                    "10.0.0.1:50000",
                    "10.0.0.2:443",
                    "CLOSE_WAIT",
                    Some([1, 2])
                ),
                (
                    12,
                    "UDP",
                    "0.0.0.0:5353",
                    "0.0.0.0:0",
                    "UNCONN",
                    Some([0, 99])
                ),
                (
                    12,
                    "UDP",
                    "10.0.0.1:51698",
                    "10.0.0.3:443",
                    "ESTABLISHED",
                    Some([5, 6])
                ),
            ]
        );
        assert!(!sockets(&out.replace("10.0.0.2:443", "oops")).unwrap().1);
        assert!(sockets("time,state,").is_none() && sockets("").is_none());
        assert_eq!(upper("SynReceived"), "SYN_RECV");
        assert_eq!(upper("FinWait2"), "FIN_WAIT2");
    }
}
