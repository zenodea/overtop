//! What there is to know about one thing: the panel that slides up, and the glance under Overlook.
use super::{view::*, world::*, *};
use std::collections::BTreeMap;

/// One line of live information. With a share, the line is a bar.
pub(super) struct Fact {
    pub label: String,
    pub value: String,
    pub tone: Color,
    pub share: Option<f64>,
}

/// Everything a details panel shows about one thing, read fresh for every frame.
pub(super) struct Panel<'a> {
    pub title: String,
    pub label: &'a str, // what the graph shows
    pub head: String,
    pub graph: Vec<(&'a Series, Color)>, // one, or a pair mirrored around the middle
    pub max: Option<f64>,
    pub who: Vec<Fact>, // instead of a graph: who used it, and for how long
    pub facts: Vec<Fact>,
}

fn service(port: &str) -> &'static str {
    match port {
        "443" => "secure web",
        "80" => "web, not encrypted",
        "22" => "SSH",
        "53" | "853" => "name lookup",
        "67" | "68" => "network setup",
        "123" => "clock sync",
        "993" | "143" => "mail",
        "587" | "465" | "25" => "sending mail",
        "3478" | "5349" => "call setup",
        "51820" => "WireGuard VPN",
        "41641" => "Tailscale",
        "5353" => "local discovery",
        _ => "unknown",
    }
}

/// Where an address is, judged from its number alone: nothing is looked up.
fn place(host: &str) -> &'static str {
    let v: Vec<u8> = host.split('.').filter_map(|p| p.parse().ok()).collect();
    match v[..] {
        [127, ..] => "this computer",
        [10, ..] | [192, 168, ..] | [172, 16..=31, ..] | [169, 254, ..] => "your local network",
        [100, 64..=127, ..] => "private VPN, like Tailscale",
        [224..=255, ..] => "broadcast",
        [_, _, _, _] => "the internet",
        _ if host == "[::1]" => "this computer",
        _ if host.starts_with("[fe8") || host.starts_with("[fd") || host.starts_with("[fc") => {
            "your local network"
        }
        _ => "the internet",
    }
}

pub(super) fn fact(label: &str, value: impl Into<String>, tone: Color) -> Fact {
    Fact {
        label: label.into(),
        value: value.into(),
        tone,
        share: None,
    }
}

pub(super) fn bar_of(
    label: &str,
    value: impl Into<String>,
    tone: Color,
    part: f64,
    all: f64,
) -> Fact {
    Fact {
        share: Some(part / all.max(1e-9)),
        ..fact(label, value, tone)
    }
}

impl World {
    /// The five biggest of something, as bars in each app's own colour.
    fn biggest(&self, pick: impl Fn(&Program) -> f64, show: impl Fn(f64) -> String) -> Vec<Fact> {
        let mut v: Vec<_> = self
            .apps
            .iter()
            .map(|(n, a)| (n, pick(a)))
            .filter(|v| v.1 > 0.)
            .collect();
        v.sort_by(|a, b| b.1.total_cmp(&a.1));
        let most = v.first().map_or(1., |v| v.1);
        v.iter()
            .take(5)
            .map(|(n, x)| bar_of(n, show(*x), palette().app(n), *x, most))
            .collect()
    }

    /// What a panel shows about one source or part, right now.
    pub fn about(&self, name: &str) -> Panel<'_> {
        let (p, s, h) = (palette(), &self.snap, &self.snap.hardware);
        let mut l = Panel {
            title: title(name).into(),
            label: "",
            head: String::new(),
            graph: vec![],
            max: None,
            who: vec![],
            facts: vec![],
        };
        let flow = |n: &str, c: Color| self.flows.get(n).map(|f| (f, c));
        let metric = |n: &str| {
            s.system
                .iter()
                .find(|m| m.name == n)
                .map_or("-", |m| m.value.as_str())
                .to_string()
        };
        let rate = |v: f64| format!("{}/s", amount(v));
        let last = |n: &str| self.flows.get(n).and_then(|f| f.back()).map_or(0., |v| v.1);
        let minute = |n: &str| {
            self.flows.get(n).map_or(0., |f| {
                f.iter()
                    .filter(|v| v.0 > self.now - 60.)
                    .map(|v| v.1)
                    .sum::<f64>()
            })
        };
        match name {
            "Memory" => {
                let (used, all) = (h.ram_used as f64, h.ram_total as f64);
                l.label = "memory in use";
                l.head = format!("{} of {}", amount(used), amount(all));
                l.graph = vec![(&self.load[1], p.ram)];
                l.max = Some(100.);
                l.facts = self.biggest(|a| a.ram as f64, amount);
            }
            "Storage" => {
                l.label = "read and written";
                l.head = format!(
                    "↓ {}  ↑ {}",
                    rate(last("disk read")),
                    rate(last("disk written"))
                );
                l.graph = flow("disk read", p.rx)
                    .into_iter()
                    .chain(flow("disk written", p.tx))
                    .collect();
                l.facts = self.biggest(|a| a.io as f64, rate);
            }
            "Hardware" => {
                l.label = "processor load";
                l.head = format!("{:.0}% cpu", recent(&self.load[0], self.now));
                l.graph = vec![(&self.load[0], p.ok)];
                l.max = Some(100.);
                l.facts.push(bar_of(
                    "Memory",
                    amount(h.ram_used as f64),
                    p.ram,
                    h.ram_used as f64,
                    h.ram_total as f64,
                ));
                l.facts.push(bar_of(
                    "Swap",
                    amount(h.swap_used as f64),
                    p.ram,
                    h.swap_used as f64,
                    h.swap_total as f64,
                ));
                let disk = (
                    h.disk_used.unwrap_or(0) as f64,
                    h.disk_total.unwrap_or(0) as f64,
                );
                l.facts
                    .push(bar_of("Disk", amount(disk.0), p.ram, disk.0, disk.1));
                l.facts.push(fact(
                    "Clock",
                    h.mhz
                        .map_or("-".into(), |m| format!("{:.1} GHz", m as f64 / 1000.)),
                    p.text,
                ));
                if let Some(fan) = h.sensors.iter().find(|m| m.value.ends_with("RPM")) {
                    l.facts.push(fact("Fan", &*fan.value, p.text));
                }
                l.facts.push(fact(
                    "Disk read",
                    rate(h.read_bps.unwrap_or(0) as f64),
                    p.rx,
                ));
                l.facts.push(fact(
                    "Disk written",
                    rate(h.write_bps.unwrap_or(0) as f64),
                    p.tx,
                ));
            }
            "Processes" => {
                l.label = "programs started";
                l.head = format!("{} running", s.processes.len());
                l.graph = flow("started", p.accent).into_iter().collect();
                let open = s.processes.iter().filter(|q| q.read_bps.is_some()).count();
                l.facts.push(fact(
                    "Started, last minute",
                    format!("{:.0}", minute("started")),
                    p.accent,
                ));
                l.facts.push(fact(
                    "Threads",
                    s.processes
                        .iter()
                        .map(|q| q.threads as usize)
                        .sum::<usize>()
                        .to_string(),
                    p.text,
                ));
                l.facts.push(bar_of(
                    "Disk use seen",
                    format!("{open}"),
                    p.warn,
                    open as f64,
                    s.processes.len() as f64,
                ));
                l.facts
                    .extend(self.biggest(|a| a.procs as f64, |v| format!("{v:.0}")));
            }
            "GPU" => {
                l.label = "graphics load";
                l.head = format!("{:.0}% busy", h.gpu.unwrap_or(0.));
                l.graph = vec![(&self.load[2], p.ok)];
                l.max = Some(100.);
                l.facts = self.biggest(|a| a.gpu, |v| format!("{v:.1}%"));
            }
            "PipeWire" | "/proc/*/fd" => {
                let mine: Vec<_> = s
                    .access
                    .iter()
                    .filter(|a| a.source.contains("PipeWire") == (name == "PipeWire"))
                    .collect();
                let what = if name == "PipeWire" {
                    "recording"
                } else {
                    "held open"
                };
                l.head = format!("{} {what}", mine.len());
                if name != "PipeWire" {
                    let seen = s
                        .sources
                        .iter()
                        .find(|q| q.name == name)
                        .and_then(|q| q.detail.split_whitespace().nth(1)?.split_once('/'));
                    if let Some((a, b)) = seen
                        .and_then(|(a, b)| Some((a.parse::<f64>().ok()?, b.parse::<f64>().ok()?)))
                    {
                        l.facts.push(bar_of(
                            "Programs checked",
                            format!("{a:.0}/{b:.0}"),
                            p.warn,
                            a,
                            b,
                        ));
                    }
                }
                let kinds: &[&str] = if name == "PipeWire" {
                    &["Microphone", "Camera", "Screen", "System audio"]
                } else {
                    &["Input", "Camera", "Microphone"]
                };
                for k in kinds {
                    let n = mine.iter().filter(|a| a.resource == *k).count();
                    l.facts.push(fact(
                        k,
                        if n == 0 { "none".into() } else { n.to_string() },
                        if n == 0 { p.muted } else { p.text },
                    ));
                }
            }
            "Interfaces" => {
                l.label = "download and upload";
                l.head = format!("↓ {}", rate(recent(&self.load[3], self.now)));
                l.graph = vec![(&self.load[3], p.rx), (&self.load[4], p.tx)];
                for i in s.interfaces.iter().filter(|i| i.rx + i.tx > 0) {
                    l.facts.push(fact(
                        &i.name,
                        format!(
                            "↓ {}  ↑ {}",
                            rate(i.rx_bps.unwrap_or(0) as f64),
                            rate(i.tx_bps.unwrap_or(0) as f64)
                        ),
                        p.text,
                    ));
                }
                let lost: u64 = s.interfaces.iter().map(|i| i.drops + i.errors).sum();
                l.facts.push(fact(
                    "Lost packets",
                    lost.to_string(),
                    if lost > 0 { p.warn } else { p.ok },
                ));
            }
            "Sockets" => {
                l.label = "connections opened";
                l.head = format!("{} open", s.connections.len());
                l.graph = flow("opened", p.rx).into_iter().collect();
                l.facts.push(fact(
                    "Opened, last minute",
                    format!("{:.0}", minute("opened")),
                    p.rx,
                ));
                let mut by: BTreeMap<&str, usize> = BTreeMap::new();
                for c in &s.connections {
                    *by.entry(&c.state).or_default() += 1;
                }
                let mut by: Vec<_> = by.into_iter().collect();
                by.sort_by_key(|v| std::cmp::Reverse(v.1));
                for (k, n) in by {
                    let c = if k == "ESTABLISHED" {
                        p.ok
                    } else if k == "LISTEN" {
                        p.rx
                    } else {
                        p.muted
                    };
                    l.facts.push(bar_of(
                        &k.to_lowercase().replace('_', " "),
                        n.to_string(),
                        c,
                        n as f64,
                        s.connections.len() as f64,
                    ));
                }
            }
            "Socket owners" => {
                let mut by: BTreeMap<&str, usize> = BTreeMap::new();
                for c in s.connections.iter().filter(|c| !c.app.is_empty()) {
                    *by.entry(&c.app).or_default() += 1;
                }
                let named: usize = by.values().sum();
                let all = s.connections.len();
                l.head = format!("{named}/{all} named");
                l.facts.push(bar_of(
                    "Named",
                    format!("{named}/{all}"),
                    p.ok,
                    named as f64,
                    all as f64,
                ));
                let mut by: Vec<_> = by.into_iter().collect();
                by.sort_by_key(|v| std::cmp::Reverse(v.1));
                let most = by.first().map_or(1, |v| v.1);
                l.facts.extend(
                    by.iter()
                        .take(6)
                        .map(|(n, k)| bar_of(n, k.to_string(), p.app(n), *k as f64, most as f64)),
                );
            }
            "TCP rates" => {
                l.label = "all connections";
                l.head = format!("↓ {}", rate(last("tcp in")));
                l.graph = flow("tcp in", p.rx)
                    .into_iter()
                    .chain(flow("tcp out", p.tx))
                    .collect();
                l.facts = self.biggest(|a| (a.rx + a.tx) as f64, rate);
            }
            "Packet counters" => {
                l.label = "packets in and out";
                l.head = format!("{:.0} per second", last("packets in") + last("packets out"));
                l.graph = flow("packets in", p.rx)
                    .into_iter()
                    .chain(flow("packets out", p.tx))
                    .collect();
                let rtt = metric("Network · TCP RTT min/med/max");
                let ms = rtt
                    .split(" / ")
                    .nth(1)
                    .and_then(|v| v.trim().parse::<f64>().ok());
                l.facts.push(fact(
                    "Typical delay",
                    ms.map_or("-".into(), |v| format!("{:.0} ms", v / 1000.)),
                    p.text,
                ));
                let (sent, again) = (
                    metric("Network · TCP segments sent"),
                    metric("Network · TCP retransmitted segments"),
                );
                if let (Ok(a), Ok(b)) = (sent.parse::<f64>(), again.parse::<f64>()) {
                    let part = b * 100. / a.max(1.);
                    l.facts.push(fact(
                        "Sent twice",
                        format!("{part:.2}%"),
                        if part > 1. { p.warn } else { p.ok },
                    ));
                }
                l.facts.push(fact(
                    "Connections cut off",
                    metric("Network · TCP resets sent"),
                    p.text,
                ));
                l.facts.push(fact(
                    "Knocks on closed ports",
                    metric("Network · UDPv4 closed port drops"),
                    p.text,
                ));
            }
            "Power" => {
                if let Some((v, state)) = self.battery() {
                    l.label = "battery";
                    let tone = if v < 15. {
                        p.err
                    } else if v < 35. {
                        p.warn
                    } else {
                        p.ok
                    };
                    l.head = format!("{v:.0}% battery");
                    l.graph = flow("battery", tone).into_iter().collect();
                    l.max = Some(100.);
                    l.facts
                        .push(bar_of("Battery", format!("{v:.0}%"), tone, v, 100.));
                    l.facts.push(fact("State", state.to_lowercase(), p.text));
                }
                l.facts
                    .push(fact("Running for", span(h.uptime as f64), p.text));
            }
            "USB" => {
                l.head = format!("{} plugged in", self.usb.len());
                l.facts = self
                    .usb
                    .iter()
                    .map(|n| fact(n, "connected", p.ok))
                    .collect();
            }
            "Startup" => {
                let (a, b) = (
                    metric("Autostart files"),
                    metric("User service files/links"),
                );
                l.head = format!(
                    "{} files",
                    a.parse::<usize>().unwrap_or(0) + b.parse::<usize>().unwrap_or(0)
                );
                l.facts = vec![
                    fact("Started with the desktop", a, p.text),
                    fact("Background services", b, p.text),
                ];
            }
            "Watched paths" | "History" | "Journal" => {
                let state = s.sources.iter().find(|s| s.name == name);
                l.head = match state.map_or("", |s| s.state.as_str()) {
                    "ok" | "partial" => "on",
                    "disabled" => "off",
                    _ => "can't see",
                }
                .into();
            }
            _ => self.sense(name, &mut l),
        }
        l
    }

    /// The same for a private device: who has it, who had it, and for how long.
    fn sense(&self, name: &str, l: &mut Panel) {
        let p = palette();
        let mine: Vec<_> = self.devices.iter().filter(|d| d.resource == name).collect();
        let held = mine.iter().find(|d| d.to.is_none());
        let sight = self.sight(name);
        l.head = held.map_or(sight.into(), |d| {
            format!("{} {}", d.app, span(self.now - d.from))
        });
        if sight != "none seen" && mine.is_empty() {
            return;
        }
        let window = mine
            .iter()
            .map(|d| self.now - d.from)
            .fold(self.watched(), f64::max);
        let time = |d: &Device| d.to.unwrap_or(self.now) - d.from;
        let mut by: BTreeMap<&str, (f64, bool)> = BTreeMap::new();
        for d in &mine {
            let e = by.entry(&d.app).or_default();
            *e = (e.0 + time(d), e.1 || d.to.is_none());
        }
        l.label = "who used it";
        for (app, (t, on)) in by {
            let tone = if on && !calm(name, app) {
                p.on(name)
            } else {
                p.app(app)
            };
            // In steps: a target that moves every frame would restart the bar's easing forever.
            let part = (t / window.max(1.) * 50.).round();
            l.who.push(bar_of(app, span(t), tone, part, 50.));
        }
        let state = |d: &&Device| if calm(name, &d.app) { p.ok } else { p.on(name) };
        l.facts.push(fact(
            "Right now",
            held.map_or("not in use".into(), |d| d.app.clone()),
            held.map_or(p.ok, state),
        ));
        l.facts
            .push(fact("Times used", mine.len().to_string(), p.text));
        l.facts.push(fact(
            "Last used",
            held.map_or_else(
                || {
                    mine.iter()
                        .filter_map(|d| d.to)
                        .reduce(f64::max)
                        .map_or("not yet".into(), |t| format!("{} ago", span(self.now - t)))
                },
                |_| "now".into(),
            ),
            p.text,
        ));
        l.facts.push(fact("Watching for", span(window), p.text));
        let mut held: Vec<_> = self
            .snap
            .access
            .iter()
            .filter(|a| a.resource == name)
            .map(|a| {
                let name = self.names.get(&a.device).unwrap_or(&a.device);
                (name.clone(), a.status.clone())
            })
            .collect();
        // Keyboards and mice before lid switches and power buttons.
        let main = ["keyboard", "touchpad", "mouse"];
        held.sort_by_key(|(n, _)| {
            main.iter()
                .position(|m| n.to_lowercase().contains(m))
                .unwrap_or(9)
        });
        for (label, status) in held {
            l.facts.push(fact(&label, status, p.muted));
        }
    }

    /// The same for one connection.
    pub fn link(&self, key: &str) -> Option<Panel<'_>> {
        let ((app, remote), c) = self.conns.iter().find(|((a, r), _)| {
            key.strip_prefix(a.as_str())
                .and_then(|k| k.strip_prefix(' '))
                == Some(r)
        })?;
        let p = palette();
        let (host, port) = remote.rsplit_once(':').unwrap_or((remote, ""));
        let known = app != "unknown";
        let owns = |c: &&Connection| {
            let mut mine = self.family.get(app).into_iter().flatten();
            c.remote == *remote
                && match c.pid {
                    Some(pid) if known => mine.any(|&i| self.snap.processes[i].pid == pid),
                    _ => !known,
                }
        };
        let sockets = self.snap.connections.iter().filter(owns);
        let ports: Vec<_> = sockets.filter_map(|c| c.local.rsplit(':').next()).collect();
        let last = c.local.rsplit(':').next().unwrap_or("-");
        let from = if ports.is_empty() {
            last.into()
        } else {
            ports.join(" ")
        };
        let others = self
            .conns
            .iter()
            .filter(|((a, _), o)| a == app && o.gone.is_none())
            .count()
            .saturating_sub(1);
        let mut facts = vec![
            fact(
                "App",
                if known {
                    app.as_str()
                } else {
                    "belongs to another user"
                },
                if known { p.app(app) } else { p.muted },
            ),
            fact("Where", place(host), p.rx),
            fact(
                "Used for",
                format!("{} (port {port})", service(port)),
                p.text,
            ),
            fact(
                "State",
                if c.gone.is_some() {
                    "closed".into()
                } else {
                    c.state.to_lowercase().replace('_', " ")
                },
                if c.gone.is_some() { p.err } else { p.ok },
            ),
            fact("Received", format!("about {}", amount(c.moved[0])), p.rx),
            fact("Sent", format!("about {}", amount(c.moved[1])), p.tx),
            fact(
                if c.sockets > 1 {
                    "From these ports"
                } else {
                    "From this port"
                },
                from,
                p.muted,
            ),
        ];
        if known {
            facts.push(fact("Its other connections", others.to_string(), p.text));
        }
        if let Some(pid) = c.pid {
            facts.push(fact("Process number", pid.to_string(), p.muted));
        }
        Some(Panel {
            title: remote.clone(),
            label: "download and upload",
            head: format!("↓ {}/s  ↑ {}/s", amount(c.rx as f64), amount(c.tx as f64)),
            graph: vec![(&c.flow[0], p.rx), (&c.flow[1], p.tx)],
            max: None,
            who: vec![],
            facts,
        })
    }
}

impl View {
    pub fn fact_line(&self, b: &mut Canvas, (x, y, n): (usize, usize, usize), f: &Fact, key: &str) {
        let p = palette();
        let value: String = f.value.chars().take(n.saturating_sub(6)).collect();
        let room = n.saturating_sub(width(&value) + 1);
        if let Some(part) = f.share {
            // Among plain lines the meter is the dotted line itself. Meters of their own line up.
            let (label, wide) = if key == "portrait" {
                let label = width(&f.label);
                (label, room.saturating_sub(label + 1))
            } else {
                let label = 16.min(room / 2);
                (label, n.saturating_sub(label + 1 + 9))
            };
            b.fit(x, y, label, &f.label, p.muted, false);
            self.bar(
                b,
                (x + label + 1, y, wide),
                &format!("{key} {}", f.label),
                part,
                f.tone,
            );
        } else {
            let e = b.fit(x, y, room, &f.label, p.muted, false) + 1;
            b.put(e, y, &"·".repeat((x + room).saturating_sub(e)), p.faint);
        }
        b.right(x + n, y, &value, f.tone);
    }

    pub fn live_graph(
        &self,
        b: &mut Canvas,
        (x, y, n, h): (usize, usize, usize, usize),
        l: &Panel,
    ) {
        let half = if l.graph.len() == 2 { h / 2 } else { h };
        for (i, (series, tone)) in l.graph.iter().enumerate() {
            let key = format!("live {} {i}", l.title);
            let top = series
                .iter()
                .filter(|v| v.0 > self.now - 63.)
                .map(|v| v.1)
                .fold(1., f64::max)
                * 1.15;
            let max = l.max.unwrap_or_else(|| self.tween(&key, top, 0.8, top));
            self.wave(
                b,
                (x, y + i * half, n, half),
                series,
                60.,
                max,
                &|_| *tone,
                i == 1,
                l.graph.len() == 2,
            );
        }
    }

    /// The small version, under the boxes: headline, graph, facts in two columns.
    pub fn glance(&self, b: &mut Canvas, (x, y, n, h): (usize, usize, usize, usize), l: &Panel) {
        let p = palette();
        if h < 3 {
            return; // a headline alone says nothing
        }
        let e = b.bold(x, y, &l.title, p.text) + 1;
        b.put(e, y, l.label, p.muted);
        b.right(x + n, y, &l.head, p.accent);
        let gh = if l.graph.is_empty() {
            0
        } else if h >= 10 {
            4
        } else {
            2
        };
        if h > gh {
            self.live_graph(b, (x, y + 1, n, gh), l);
        }
        let from = y + 1 + gh;
        let room = h.saturating_sub(1 + gh);
        let lines: Vec<_> = l.who.iter().chain(&l.facts).take(2 * room).collect();
        for ((i, f), (row, fx, fw)) in
            lines
                .iter()
                .enumerate()
                .zip(grid(lines.len().next_multiple_of(2), 2, x, n, 3))
        {
            self.fact_line(
                b,
                (fx, from + row, fw),
                f,
                &format!("glance{i} {}", l.title),
            );
        }
    }

    /// The full version, sliding up from the bottom: graph or people on the left, facts on
    /// the right.
    pub fn sheet(&self, b: &mut Canvas, (x, w): (usize, usize), l: Option<Panel>) -> usize {
        let full = if b.h >= 34 { 12 } else { 9 };
        let on = self.open[self.slot()];
        let panel = self
            .tween("sheet", if on { full as f64 } else { 0. }, 0.24, 0.)
            .round() as usize;
        let bottom = b.h - 2;
        if panel < 2 {
            return 0;
        }
        let y = bottom - panel;
        b.floor = bottom;
        for yy in y - 1..bottom {
            b.clear(x, yy, w);
        }
        self.leaf(b, (x, y, w, full), l);
        b.floor = b.h;
        panel + 1
    }

    /// What is written on it.
    pub fn leaf(
        &self,
        b: &mut Canvas,
        (x, y, w, full): (usize, usize, usize, usize),
        l: Option<Panel>,
    ) {
        let p = palette();
        let Some(l) = l else {
            self.section(b, x, y, w, "Details", "closed");
            return;
        };
        self.section(b, x, y, w, &l.title, &l.head);
        let cells = grid(2, 2, x + 2, w - 2, 4);
        let ((_, lx, n), (_, rx, rn)) = (cells[0], cells[1]);
        let top = y + if full >= 12 { 2 } else { 1 };
        let rows = y + full - top;
        b.put(lx, top, l.label, p.muted);
        b.right(
            lx + n,
            top,
            if l.who.is_empty() && l.graph.is_empty() {
                ""
            } else if l.graph.is_empty() {
                "since start"
            } else {
                "60s"
            },
            p.muted,
        );
        let gh = (rows - 1) / 2 * 2; // even, so mirrored halves match
        if l.graph.is_empty() {
            for (i, f) in l.who.iter().take(gh).enumerate() {
                self.fact_line(b, (lx, top + 1 + i, n), f, &format!("who {}", l.title));
            }
            if l.who.is_empty() {
                b.put(
                    lx,
                    top + usize::from(!l.label.is_empty()),
                    if l.label.is_empty() { "" } else { "nobody yet" },
                    p.faint,
                );
            }
        } else {
            self.live_graph(b, (lx, top + 1, n, gh), &l);
        }
        for (i, f) in l.facts.iter().take(rows).enumerate() {
            self.fact_line(b, (rx, top + i, rn), f, &format!("sheet {}", l.title));
        }
    }

    /// Two equal halves: load and traffic as graphs, facts and connections below. Every
    /// number and graph keeps moving while it is open.
    pub fn details(&self, b: &mut Canvas, (x, y, w, h): (usize, usize, usize, usize)) {
        let p = palette();
        let name = self.pick[OVERVIEW].as_str();
        let Some(a) = self.apps.get(name) else {
            self.section(b, x, y, w, name, "not running");
            return;
        };
        self.section(
            b,
            x,
            y,
            w,
            name,
            &a.exe.chars().take(w * 2 / 3).collect::<String>(),
        );
        let air = usize::from(h >= 12); // room for blank lines
        let cells = grid(2, 2, x + 2, w - 2, 4);
        let ((_, lx, n), (_, gx, gn)) = (cells[0], cells[1]);
        let gh = (h.saturating_sub(6 + 2 * air) / 2 * 2).clamp(2, 10);
        let top = y + 1 + air;
        let peak = a.trend.iter().map(|v| v.1).fold(10., f64::max);
        let e = b.bold(lx, top, "CPU ", p.text);
        b.bold(e, top, &format!("{:.1}%", a.cpu), p.heat(a.cpu / 100.));
        b.right(lx + n, top, &format!("peak {peak:.0}%"), p.muted);
        let max = self.tween("detail", peak * 1.1, 0.4, peak * 1.1);
        self.wave(
            b,
            (lx, top + 1, n, gh),
            &a.trend,
            60.,
            max,
            &|_| p.app(name),
            false,
            false,
        );
        let [rx, tx] = &a.flow;
        let rate = |v: u64| format!("{}/s", amount(v as f64));
        let e = b.bold(gx, top, "↓ ", p.rx);
        let e = b.bold(e, top, &rate(a.rx), p.rx);
        let e = b.bold(e + 3, top, "↑ ", p.tx);
        b.bold(e, top, &rate(a.tx), p.tx);
        b.right(gx + gn, top, "60s", p.muted);
        let (u, d) = (self.peak("arx", rx, 60.), self.peak("atx", tx, 60.));
        self.wave(
            b,
            (gx, top + 1, gn, gh / 2),
            rx,
            60.,
            u,
            &|_| p.rx,
            false,
            true,
        );
        self.wave(
            b,
            (gx, top + 1 + gh / 2, gn, gh / 2),
            tx,
            60.,
            d,
            &|_| p.tx,
            true,
            true,
        );
        let top = top + 1 + gh + air;
        let devices = if a.devices.is_empty() {
            "none seen".into()
        } else {
            a.devices.join(", ")
        };
        let facts = [
            ("Memory", amount(a.ram as f64)),
            ("GPU", format!("{:.1}%", a.gpu)),
            ("Processes", a.procs.to_string()),
            ("Devices", devices),
        ];
        for (i, (k, v)) in facts.iter().enumerate() {
            let e = b.put(lx, top + i, k, p.muted) + 1;
            let v: String = v.chars().take(n - 12).collect();
            let s = lx + n - v.chars().count();
            b.put(e, top + i, &"·".repeat(s.saturating_sub(e + 1)), p.faint);
            b.put(s, top + i, &v, p.text);
        }
        let mut hosts: Vec<_> = self
            .conns
            .iter()
            .filter(|((n, _), c)| n == name && c.gone.is_none())
            .collect();
        hosts.sort_by_key(|(_, c)| std::cmp::Reverse(c.rx + c.tx));
        if hosts.is_empty() {
            b.put(gx, top, "No connections", p.faint);
        }
        let shown = if hosts.len() > 4 { 3 } else { 4 };
        for (i, ((_, r), c)) in hosts.iter().take(shown).enumerate() {
            b.fit(gx, top + i, gn.saturating_sub(12), r, p.rx, false);
            self.rates(b, gx + gn, top + i, c.rx, c.tx);
        }
        if hosts.len() > 4 {
            b.put(gx, top + 3, &format!("{} more", hosts.len() - 3), p.muted);
        }
    }

    /// Beside the processes: the one under the cursor, as it is right now.
    pub fn portrait(&self, b: &mut Canvas, x: usize, n: usize) {
        let (p, bottom) = (palette(), b.h - 2);
        let s = &self.snap;
        let Some(q) = self.chosen.get().and_then(|pid| s.process(pid)) else {
            self.section(b, x, 2, n, "Process", "");
            b.put(x + 2, 3, "Nothing picked", p.faint);
            return;
        };
        b.floor = bottom;
        let title: String = q.name.chars().take(n - 14).collect();
        self.section(b, x, 2, n, &title, &q.pid.to_string());
        let cpu = q.cpu.unwrap_or(0.);
        let gh = if bottom >= 34 { 6 } else { 4 };
        let e = b.bold(x + 2, 3, "CPU ", p.text);
        b.bold(e, 3, &format!("{cpu:.1}%"), p.heat(cpu / 100.));
        if let Some((_, track)) = self.tracks.get(&q.pid) {
            let peak = track.iter().map(|v| v.1).fold(0., f64::max);
            b.right(x + n, 3, &format!("peak {peak:.0}%"), p.muted);
            let top = peak.max(5.) * 1.1;
            let top = self.tween(&format!("track {}", q.pid), top, 0.6, top);
            let area = (x + 2, 4, n - 2, gh);
            self.wave(b, area, track, 60., top, &|_| p.app(&q.name), false, false);
        }
        let pair = |a: Option<u64>, z: Option<u64>| match (a, z) {
            (None, None) => "-".into(),
            (a, z) => [a, z].map(|v| amount(v.unwrap_or(0) as f64)).join("/"),
        };
        let state = match q.state.as_str() {
            "R" => "running",
            "S" | "I" => "waiting",
            "D" => "waiting for a disk",
            "T" | "t" => "paused",
            "Z" => "ended, not cleaned up",
            other => other,
        };
        let part = q.ram as f64 / s.hardware.ram_total.max(1) as f64;
        let quiet = |text: &str| if text == "-" { p.faint } else { p.text };
        let (disk, net) = (pair(q.read_bps, q.write_bps), pair(q.rx_bps, q.tx_bps));
        let mut facts = vec![
            fact(
                "State",
                state,
                if state == "running" { p.ok } else { p.text },
            ),
            bar_of("Memory", amount(q.ram as f64), p.ram, part, 1.),
            fact("Threads", q.threads.to_string(), p.text),
            fact("Disk r/w", disk.as_str(), quiet(&disk)),
            fact("Network ↓/↑", net.as_str(), quiet(&net)),
        ];
        if q.start > 0 {
            facts.push(fact("Running for", data::age(s.at - q.start), p.text));
        }
        let mut y = 5 + gh;
        for f in &facts {
            self.fact_line(b, (x + 2, y, n - 2), f, "portrait");
            y += 1;
        }
        // Where it comes from: the last few parents, each one step further in.
        let mut line = vec![q];
        while let Some(up) = s.process(line[line.len() - 1].ppid)
            && line.len() < 5
            && line.iter().all(|c| c.pid != up.pid)
        {
            line.push(up);
        }
        let below = s
            .processes
            .iter()
            .filter(|c| c.ppid == q.pid && c.pid != q.pid);
        let note = match below.count() {
            0 => String::new(),
            1 => "1 child".into(),
            k => format!("{k} children"),
        };
        y += 1;
        if y + 1 < bottom {
            self.section(b, x, y, n, "Started by", &note);
        }
        for (i, c) in line.iter().rev().enumerate() {
            y += 1;
            let lead = match i {
                0 => String::new(),
                _ => format!("{}└ ", "  ".repeat(i - 1)),
            };
            let e = b.put(x + 2, y, &lead, p.faint);
            let me = c.pid == q.pid;
            let tone = if me { p.app(&c.name) } else { p.muted };
            b.fit(e, y, (x + n).saturating_sub(e), &c.name, tone, me);
        }
        y += 2;
        let mut links: Vec<_> = s
            .connections
            .iter()
            .filter(|c| c.pid == Some(q.pid) && !matches!(c.state.as_str(), "LISTEN" | "UNCONN"))
            .collect();
        links.sort_by_key(|c| std::cmp::Reverse(c.rx_bps.unwrap_or(0) + c.tx_bps.unwrap_or(0)));
        let mut held: Vec<_> = s.access.iter().filter(|a| a.pid == Some(q.pid)).collect();
        held.dedup_by(|a, z| a.resource == z.resource);
        // Devices are the rarer news, so they always keep their place.
        let keep = if held.is_empty() { 0 } else { held.len() + 2 };
        if y + 1 < bottom {
            let note = links.len().to_string();
            self.section(
                b,
                x,
                y,
                n,
                "Connections",
                if links.is_empty() { "" } else { &note },
            );
            y += 1;
            if links.is_empty() {
                b.put(x + 2, y, "none", p.faint);
                y += 1;
            }
            let room = bottom.saturating_sub(y + keep).max(1);
            for c in links.iter().take(room) {
                b.fit(x + 2, y, n.saturating_sub(14), &c.remote, p.rx, false);
                let flow = |v: Option<u64>| v.unwrap_or(0);
                self.rates(b, x + n, y, flow(c.rx_bps), flow(c.tx_bps));
                y += 1;
            }
            y += 1;
        }
        if !held.is_empty() && y + 1 < bottom {
            self.section(b, x, y, n, "Devices", "");
            for a in held {
                y += 1;
                b.put(x + 2, y, &a.resource, p.text);
                let calm = calm(&a.resource, &a.app);
                let tone = if calm { p.muted } else { p.on(&a.resource) };
                b.right(x + n, y, &span((s.at - a.since) as f64), tone);
            }
        }
        b.floor = b.h;
    }
}
