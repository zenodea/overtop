use super::*;
use std::net::{IpAddr, SocketAddr};

#[derive(Default)]
pub(super) struct Network {
    links: HashMap<String, [u64; 2]>,
    sockets: HashMap<u64, Counters>,
}

struct Counters {
    owner: Option<(u32, i64)>,
    since: i64,
    rx: u64,
    tx: u64,
}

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
    let (host, port) = addr.rsplit_once('.')?;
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

struct Socket {
    connection: Connection,
    generation: Option<u64>,
    rx: u64,
    tx: u64,
}

fn socket(row: &str, header: &[&str]) -> Option<Socket> {
    let fields: Vec<_> = row.split_whitespace().collect();
    let proto = *fields.first()?;
    let tcp = match proto {
        "tcp4" | "tcp6" | "tcp46" => true,
        "udp4" | "udp6" | "udp46" => false,
        _ => return None,
    };
    let v6 = proto.ends_with('6');
    let local = endpoint(fields.get(3)?, v6)?;
    let remote = endpoint(fields.get(4)?, v6)?;
    let state = if tcp {
        *fields.get(5)?
    } else if fields[4] == "*.*" {
        "UNCONN"
    } else {
        "ESTABLISHED"
    };
    let bytes = if tcp { 6 } else { 5 };
    // New macOS prints "process name:pid", older releases separate pid/epid.
    // Count from the right to avoid parsing any part of a name as a PID.
    let column = |key| {
        header
            .iter()
            .rev()
            .position(|&h| h == key)
            .and_then(|i| fields.iter().rev().nth(i).copied())
    };
    let pid = column("pid")
        .or_else(|| column("process:pid")?.rsplit_once(':').map(|(_, p)| p))
        .and_then(|p| p.parse::<u32>().ok())
        .filter(|&p| p > 0 && p <= i32::MAX as u32);
    let generation = column("gencnt")
        .and_then(|v| u64::from_str_radix(v, 16).ok())
        .filter(|&n| n != 0);
    let connection = Connection {
        protocol: if tcp { "TCP" } else { "UDP" }.into(),
        local,
        remote,
        state: state.into(),
        pid,
        ..Connection::default()
    };
    Some(Socket {
        connection,
        generation,
        rx: fields.get(bytes)?.parse().ok()?,
        tx: fields.get(bytes + 1)?.parse().ok()?,
    })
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

        let mut tables = 0;
        let mut incomplete = false;
        let mut owners: HashMap<_, _> = s.processes.iter_mut().map(|p| (p.pid, p)).collect();
        for protocol in ["tcp", "udp"] {
            let Ok(out) = output("/usr/sbin/netstat", &["-anbvW", "-p", protocol]) else {
                continue;
            };
            let Some(line) = out.lines().find(|l| l.starts_with("Proto")) else {
                continue;
            };
            let header: Vec<_> = line.split_whitespace().collect();
            if !header.windows(2).any(|w| w == ["rxbytes", "txbytes"]) {
                continue;
            }
            tables += 1;
            for row in out.lines().filter(|r| r.starts_with(protocol)) {
                let Some(socket) = socket(row, &header) else {
                    incomplete = true;
                    continue;
                };
                let mut c = socket.connection;
                // Darwin also lists UDP sockets before bind(). They are not listeners.
                if c.state == "UNCONN" && c.local.ends_with(":0") {
                    continue;
                }
                c.since = s.at;
                let mut process = c.pid.and_then(|id| owners.get_mut(&id));
                let owner = process.as_ref().map(|p| (p.pid, p.start));
                if let Some(p) = process.as_ref() {
                    c.app.clone_from(&p.name);
                }
                // A PID/address tuple can be reused. Only compare the same socket generation.
                if let Some(id) = socket.generation {
                    if let Some(prev) = old.sockets.get(&id).filter(|prev| prev.owner == owner) {
                        c.since = prev.since;
                        c.rx_bps = rate(socket.rx, prev.rx, elapsed);
                        c.tx_bps = rate(socket.tx, prev.tx, elapsed);
                        if let Some(p) = process.as_mut() {
                            if let Some(rx) = c.rx_bps {
                                p.rx_bps = Some(p.rx_bps.unwrap_or(0).saturating_add(rx));
                            }
                            if let Some(tx) = c.tx_bps {
                                p.tx_bps = Some(p.tx_bps.unwrap_or(0).saturating_add(tx));
                            }
                        }
                    }
                    self.sockets.insert(
                        id,
                        Counters {
                            owner,
                            since: c.since,
                            rx: socket.rx,
                            tx: socket.tx,
                        },
                    );
                }
                s.connections.push(c);
            }
        }
        let state = if tables == 0 {
            "unavailable"
        } else if tables < 2 || incomplete {
            "partial"
        } else {
            "ok"
        };
        s.source("Sockets", state, format!("{tables}/2 netstat TCP/UDP tables; PID is last socket user, not necessarily sole owner"));
        s.source(
            "TCP rates",
            if self.sockets.is_empty() {
                "unavailable"
            } else {
                "partial"
            },
            "Only sockets with generation counters seen across samples; short flows missed",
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
    fn numeric_netstat_old_and_new() {
        let old = "Proto Recv-Q Send-Q Local Address Foreign Address (state) rxbytes txbytes rhiwat shiwat pid epid state options";
        let udp = socket(
            "udp4 0 0 *.5353 *.* 2 4 100 200 789 0 0080 0000",
            &old.split_whitespace().collect::<Vec<_>>(),
        )
        .unwrap();
        assert_eq!(udp.connection.pid, Some(789));
        assert_eq!(udp.connection.state, "UNCONN");
        assert_eq!(udp.connection.local, "0.0.0.0:5353");
        assert_eq!(udp.generation, None);
        let new = "Proto Recv-Q Send-Q Local Address Foreign Address (state) rxbytes txbytes rhiwat shiwat process:pid state options gencnt flags flags1 usecnt rtncnt fltrs";
        let s = socket("tcp6 0 0 ::1.1337 2001:db8::1.443 ESTABLISHED 400 9999 1 2 Test App:987 010 0 000a 0 0 1 0 0", &new.split_whitespace().collect::<Vec<_>>()).unwrap();
        assert_eq!(s.connection.remote, "[2001:db8::1]:443");
        assert_eq!(
            (s.connection.pid, s.generation, s.rx, s.tx),
            (Some(987), Some(10), 400, 9999)
        );
        assert!(socket("tcp4 0 0 *.80", &[]).is_none());
    }
}
