use super::*;
use std::collections::BTreeMap;

pub(super) const PAGES: [&str; 9] = [
    "Overview",
    "Processes",
    "Privacy",
    "Network",
    "Hardware",
    "System",
    "History",
    "Detections",
    "Settings",
];
pub(super) const RESOURCES: [&str; 7] = [
    "Microphone",
    "Screen",
    "Camera",
    "System audio",
    "Input",
    "Screenshot",
    "Clipboard",
];
pub(super) const SORTS: [&str; 6] = ["CPU", "RAM", "GPU", "Upload", "PID", "Name"];
pub(super) fn tabs(page: usize) -> &'static [&'static str] {
    match page {
        1 => &["Processes", "Apps", "Tree", "I/O"],
        2 => &["Resources", "Sessions", "Coverage"],
        3 => &[
            "Connections",
            "Bandwidth",
            "Destinations",
            "Listeners",
            "Packets",
            "Diagnostics",
            "History",
        ],
        4 => &["Hardware", "Cores", "Sensors"],
        5 => &["System", "Changes", "Logs", "Coverage"],
        6 => &[
            "All",
            "Privacy",
            "Network",
            "Process",
            "System",
            "Monitoring",
            "Log",
        ],
        7 => &["All", "Notice", "Warning", "Critical"],
        8 => &["Settings", "Storage", "Coverage"],
        _ => &["Overview"],
    }
}

pub(super) fn bytes(n: u64) -> String {
    let mut x = n as f64;
    for unit in ["B", "K", "M", "G", "T", "P"] {
        if x < 1024.0 {
            return if x >= 100. || unit == "B" {
                format!("{x:.0}{unit}")
            } else {
                format!("{x:.1}{unit}")
            };
        }
        x /= 1024.;
    }
    format!("{x:.1}E")
}
pub(super) fn size(n: Option<u64>) -> String {
    n.map(bytes).unwrap_or_else(dash)
}
pub(super) fn rate(n: Option<u64>) -> String {
    n.map(|v| format!("{}/s", bytes(v))).unwrap_or_else(dash)
}
pub(super) fn pct(n: Option<f64>) -> String {
    n.map(|v| format!("{v:.1}%")).unwrap_or_else(dash)
}
pub(super) fn dash() -> String {
    "—".to_owned()
}
pub(super) fn age(n: i64) -> String {
    match n {
        ..0 => dash(),
        0..60 => format!("{n}s"),
        60..3600 => format!("{}m {:02}s", n / 60, n % 60),
        3600..86400 => format!("{}h {:02}m", n / 3600, n / 60 % 60),
        _ => format!("{}d {}h", n / 86400, n / 3600 % 24),
    }
}
pub(super) fn clock(at: i64) -> String {
    format!("{:02}:{:02}:{:02}", at / 3600 % 24, at / 60 % 60, at % 60)
}
// Civil date from days since the Unix epoch; H. Hinnant's Gregorian era algorithm.
pub(super) fn timestamp(at: i64) -> String {
    if at <= 0 {
        return dash();
    }
    let z = at / 86400 + 719468;
    let era = z / 146097;
    let d = z % 146097;
    let y = (d - d / 1460 + d / 36524 - d / 146096) / 365;
    let day = d - (365 * y + y / 4 - y / 100);
    let m = (5 * day + 2) / 153;
    let date = day - (153 * m + 2) / 5 + 1;
    let month = if m < 10 { m + 3 } else { m - 9 };
    let year = y + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{date:02} {} UTC", clock(at))
}
pub(super) fn total_net(s: &Snapshot, upload: bool) -> Option<u64> {
    s.interfaces
        .iter()
        .filter(|i| i.name != "lo" && i.name != "lo0")
        .filter_map(|i| if upload { i.tx_bps } else { i.rx_bps })
        .reduce(u64::saturating_add)
}
pub(super) fn color(state: &str) -> Style {
    match state {
        "ok" => Good,
        "critical" => Bad,
        "warning" | "partial" | "unavailable" => Warn,
        "notice" | "open" | "streaming" => Accent,
        _ => Dim,
    }
}
pub(super) fn evidence(s: &Snapshot, resource: &str) -> (String, Style) {
    if s.sources
        .iter()
        .any(|src| src.name == "Privacy" && src.state == "disabled")
    {
        return ("disabled".into(), Dim);
    }
    match s
        .sources
        .iter()
        .find(|c| c.name == resource)
        .map(|c| c.state.as_str())
    {
        Some("ok") => ("Idle".into(), Good),
        Some(state) => (state.into(), color(state)),
        None => ("unobserved".into(), Dim),
    }
}
pub(super) fn last_access<'a>(events: &'a [Event], resource: &str) -> Option<&'a Event> {
    events.iter().find(|e| {
        (e.kind == "privacy" || (resource == "Clipboard" && e.kind == "system"))
            && e.resource == resource
    })
}
fn event_lines(e: &Event) -> Vec<String> {
    vec![
        format!("{}  ·  {}  ·  {}", timestamp(e.at), e.kind, e.level),
        e.title.clone(),
        e.detail.clone(),
        format!("{}  {}  {}", e.resource, e.action, e.app),
        format!(
            "PID {}  ·  Process start {}",
            e.pid.map(|n| n.to_string()).unwrap_or_else(dash),
            timestamp(e.start)
        ),
        format!("Sample time  {}", e.at),
    ]
}

#[derive(Default)]
pub(super) struct Table {
    pub headings: Vec<&'static str>,
    pub widths: Vec<usize>,
    pub rows: Vec<Row>,
    pub empty: &'static str,
}
pub(super) struct Row {
    pub cells: Vec<String>,
    pub style: Style,
    pub pid: Option<u32>,
    pub details: Vec<String>,
    pub at: Option<i64>,
}
impl Table {
    fn columns(&mut self, pairs: &[(&'static str, usize)]) {
        for (name, w) in pairs {
            self.headings.push(name);
            self.widths.push(*w);
        }
    }
    fn add(&mut self, cells: Vec<String>, style: Style) -> &mut Row {
        self.rows.push(Row {
            cells,
            style,
            pid: None,
            details: vec![],
            at: None,
        });
        self.rows.last_mut().unwrap()
    }
    fn metric(&mut self, name: &str, value: String) {
        self.add(vec![name.into(), value], Accent);
    }
    fn metric_rows(&mut self, metrics: &[Metric]) {
        self.columns(&[("METRIC", 30), ("VALUE", 30)]);
        for m in metrics {
            self.metric(&m.name, m.value.clone());
        }
    }
    fn sources(&mut self, s: &Snapshot) {
        self.columns(&[
            ("SOURCE", 20),
            ("COVERAGE", 13),
            ("EVIDENCE / LIMITATIONS", 32),
        ]);
        for c in &s.sources {
            self.add(
                vec![c.name.clone(), c.state.clone(), c.detail.clone()],
                color(&c.state),
            );
        }
    }
    fn events(&mut self, events: &[Event], kind: &str, level: &str, hidden: &[Event]) {
        self.columns(&[
            ("UTC", 10),
            ("KIND", 12),
            ("LEVEL", 10),
            ("EVENT", 35),
            ("APP", 16),
        ]);
        for e in events {
            if (!kind.is_empty() && e.kind != kind)
                || (!level.is_empty() && e.level != level)
                || hidden.contains(e)
            {
                continue;
            }
            let r = self.add(
                vec![
                    clock(e.at),
                    e.kind.clone(),
                    e.level.clone(),
                    e.title.clone(),
                    e.app.clone(),
                ],
                color(&e.level),
            );
            r.at = Some(e.at);
            r.details = event_lines(e);
        }
        self.empty = "No matching events in this window";
    }
}
fn process_order(a: &Process, b: &Process, sort: usize) -> std::cmp::Ordering {
    match sort {
        1 => b.ram.cmp(&a.ram),
        2 => b
            .gpu
            .partial_cmp(&a.gpu)
            .unwrap_or(std::cmp::Ordering::Equal),
        3 => b.tx_bps.cmp(&a.tx_bps),
        4 => a.pid.cmp(&b.pid),
        5 => a.name.cmp(&b.name),
        _ => b
            .cpu
            .partial_cmp(&a.cpu)
            .unwrap_or(std::cmp::Ordering::Equal),
    }
    .then_with(|| a.pid.cmp(&b.pid))
}
fn add_opt<T: std::ops::Add<Output = T> + Copy>(a: Option<T>, b: Option<T>) -> Option<T> {
    match (a, b) {
        (Some(l), Some(r)) => Some(l + r),
        _ => a.or(b),
    }
}
fn access_for(s: &Snapshot, pid: u32) -> String {
    s.access
        .iter()
        .filter(|a| a.pid == Some(pid))
        .map(|a| a.resource.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}
fn process_table(t: &mut Table, s: &Snapshot, tab: usize, sort: usize) {
    let io = tab == 3;
    let groups = tab == 1;
    t.columns(&[
        (
            if groups {
                "APP / EXECUTABLE"
            } else {
                "PROCESS"
            },
            22,
        ),
        (if groups { "COUNT" } else { "PID" }, 8),
    ]);
    if io {
        t.columns(&[
            ("READ", 11),
            ("WRITE", 11),
            ("DOWN", 11),
            ("UP", 11),
            ("THREADS", 9),
            ("NICE", 6),
        ]);
    } else {
        t.columns(&[
            ("CPU", 9),
            ("RAM", 9),
            ("GPU", 8),
            ("UP", 10),
            ("ACCESS", 18),
            ("USER", 12),
            ("STATE", 7),
        ]);
    }
    let mut rows: Vec<(&Process, String)> = Vec::new();
    let mut grouped = BTreeMap::<&str, (Process, Vec<u32>)>::new();
    if groups {
        for p in &s.processes {
            let key = if p.exe.is_empty() { &p.name } else { &p.exe };
            let (a, ids) = grouped.entry(key).or_insert_with(|| {
                (
                    Process {
                        name: p.name.clone(),
                        exe: p.exe.clone(),
                        ..Default::default()
                    },
                    Vec::new(),
                )
            });
            a.ram = a.ram.saturating_add(p.ram);
            a.cpu = add_opt(a.cpu, p.cpu);
            a.gpu = add_opt(a.gpu, p.gpu);
            a.tx_bps = add_opt(a.tx_bps, p.tx_bps);
            ids.push(p.pid);
        }
        rows.extend(grouped.values().map(|(p, _)| (p, String::new())));
    } else if tab == 2 {
        let mut children = BTreeMap::<u32, Vec<&Process>>::new();
        let mut visited = std::collections::HashSet::new();
        for p in &s.processes {
            children.entry(p.ppid).or_default().push(p);
        }
        let pids: std::collections::HashSet<_> = s.processes.iter().map(|p| p.pid).collect();
        let mut pending: Vec<_> = s
            .processes
            .iter()
            .filter(|p| !pids.contains(&p.ppid) || p.pid == p.ppid)
            .map(|p| (p, 0usize))
            .collect();
        while let Some((p, depth)) = pending.pop() {
            if !visited.insert(p.pid) {
                continue;
            }
            rows.push((
                p,
                if depth == 0 {
                    String::new()
                } else {
                    format!("{}└ ", "  ".repeat(depth.min(6) - 1))
                },
            ));
            if let Some(v) = children.get(&p.pid) {
                pending.extend(v.iter().rev().map(|&child| (child, depth + 1)));
            }
        }
        rows.extend(
            s.processes
                .iter()
                .filter(|p| !visited.contains(&p.pid))
                .map(|p| (p, String::new())),
        );
    } else {
        rows.extend(s.processes.iter().map(|p| (p, String::new())));
    }
    if tab != 2 {
        rows.sort_by(|a, b| process_order(a.0, b.0, sort));
    }
    for (p, prefix) in rows {
        let ids = if groups {
            let key = if p.exe.is_empty() { &p.name } else { &p.exe };
            Some(&grouped[key.as_str()].1)
        } else {
            None
        };
        let access = match ids {
            Some(list) => list
                .iter()
                .map(|&id| access_for(s, id))
                .filter(|a| !a.is_empty())
                .collect::<Vec<_>>()
                .join(" "),
            None => access_for(s, p.pid),
        };
        let style = if access.is_empty() { Normal } else { Accent };
        let mut cells = vec![
            format!("{prefix}{}", p.name),
            ids.map_or_else(|| p.pid.to_string(), |ids| ids.len().to_string()),
        ];
        if io {
            cells.extend([
                rate(p.read_bps),
                rate(p.write_bps),
                rate(p.rx_bps),
                rate(p.tx_bps),
                p.threads.to_string(),
                p.nice.to_string(),
            ]);
        } else {
            cells.extend([
                pct(p.cpu),
                bytes(p.ram),
                pct(p.gpu),
                rate(p.tx_bps),
                access,
                p.user.clone(),
                p.state.clone(),
            ]);
        }
        let r = t.add(cells, style);
        if let Some(ids) = ids {
            r.details = vec![
                p.exe.clone(),
                format!(
                    "{} processes · summed resident RAM {} (shared memory may overlap)",
                    ids.len(),
                    bytes(p.ram)
                ),
                format!("PIDs: {ids:?}"),
            ];
        } else {
            r.pid = Some(p.pid);
        }
    }
}
// Merge overlapping windows rather than adding concurrent readers' durations twice.
fn stream_summary(s: &Snapshot, events: &[Event], resource: &str) -> Option<String> {
    let midnight = s.at - s.at.rem_euclid(86400);
    let mut windows: Vec<_> = events
        .iter()
        .filter(|e| {
            e.kind == "privacy"
                && e.resource == resource
                && e.access_status == "streaming"
                && e.action == "stopped"
                && e.at >= midnight
                && e.at <= s.at
        })
        .filter_map(|e| Some((e.observed_since?.max(midnight), e.at)))
        .collect();
    windows.extend(
        s.access
            .iter()
            .filter(|a| a.resource == resource && a.status == "streaming")
            .map(|a| (a.since.max(midnight), s.at)),
    );
    if windows.is_empty() {
        return None;
    }
    windows.sort_unstable();
    let mut end = midnight;
    let mut duration = 0;
    for &(start, stop) in &windows {
        duration += (stop - start.max(end)).max(0);
        end = end.max(stop);
    }
    Some(format!(
        "Today (UTC) · {} observed streams · ~{} active in this window",
        windows.len(),
        age(duration)
    ))
}
fn privacy(t: &mut Table, s: &Snapshot, events: &[Event]) {
    t.columns(&[
        ("RESOURCE", 16),
        ("OBSERVED", 14),
        ("APP", 17),
        ("PID", 8),
        ("PERMISSION", 14),
        ("DURATION", 12),
        ("SOURCE", 14),
    ]);
    for name in RESOURCES {
        let detail = |rows: &mut Vec<String>| {
            if let Some(c) = s.sources.iter().find(|c| c.name == name) {
                rows.push(format!("Coverage: {} · {}", c.state, c.detail));
            }
            if let Some(summary) = stream_summary(s, events, name) {
                rows.push(summary);
            }
            if let Some(e) = events.iter().find(|e| {
                e.kind == "privacy" && e.resource == name && e.access_status == "streaming"
            }) {
                rows.push(format!(
                    "Last stream event: {} · {} · {}",
                    timestamp(e.at),
                    e.app,
                    e.action
                ));
            }
            rows.push("RECENT ACTIVITY".into());
            for e in events
                .iter()
                .filter(|e| {
                    (e.kind == "privacy" || (name == "Clipboard" && e.kind == "system"))
                        && e.resource == name
                })
                .take(20)
            {
                rows.push(format!(
                    "{}  {}  {}  {}",
                    timestamp(e.at),
                    e.app,
                    e.action,
                    e.detail
                ));
            }
        };
        let mut any = false;
        for a in s.access.iter().filter(|a| a.resource == name) {
            any = true;
            let r = t.add(
                vec![
                    name.into(),
                    a.status.clone(),
                    a.app.clone(),
                    a.pid.map(|v| v.to_string()).unwrap_or_else(dash),
                    a.permission.clone(),
                    age(s.at - a.since),
                    a.source.clone(),
                ],
                color(&a.status),
            );
            r.details = vec![
                format!("{} · {} · {}", a.app, a.resource, a.status),
                format!("Device: {}", a.device),
                format!("Source: {} · Permission: {}", a.source, a.permission),
                format!("Observed since {}", timestamp(a.since)),
            ];
            if let Some(p) = a.pid.and_then(|pid| s.process(pid)) {
                r.details.push(format!(
                    "PID {} · {} · CPU {} · ↑ {}",
                    p.pid,
                    p.exe,
                    pct(p.cpu),
                    rate(p.tx_bps)
                ));
            }
            detail(&mut r.details);
        }
        if !any {
            let (state, style) = evidence(s, name);
            let last = last_access(events, name).map_or_else(
                || "No history in this window".into(),
                |e| format!("{} · {} ago · {}", e.app, age(s.at - e.at), e.action),
            );
            let r = t.add(vec![name.into(), state, last], style);
            detail(&mut r.details);
        }
    }
}
fn network(t: &mut Table, s: &Snapshot, tab: usize) {
    match tab {
        0 | 3 => {
            t.columns(&[
                ("APP", 16),
                ("PID", 8),
                ("NET", 6),
                ("REMOTE", 24),
                ("STATE", 14),
                ("↑ TX", 10),
                ("↓ RX", 10),
                ("LOCAL", 22),
                ("AGE", 10),
            ]);
            for c in &s.connections {
                let listener = matches!(c.state.as_str(), "LISTEN" | "UNCONN");
                if (tab == 3) != listener {
                    continue;
                }
                let r = t.add(
                    vec![
                        c.app.clone(),
                        c.pid.map(|pid| pid.to_string()).unwrap_or_else(dash),
                        c.protocol.clone(),
                        if listener {
                            c.local.clone()
                        } else {
                            c.remote.clone()
                        },
                        c.state.clone(),
                        rate(c.tx_bps),
                        rate(c.rx_bps),
                        c.local.clone(),
                        age(s.at - c.since),
                    ],
                    if listener { Blue } else { Accent },
                );
                r.details = vec![
                    format!("{}  ·  {}  ·  {}", c.app, c.protocol, c.state),
                    format!("Local: {}", c.local),
                    format!("Remote: {}", c.remote),
                    format!("Observed since {}", timestamp(c.since)),
                    format!("↓ {}   ↑ {}", rate(c.rx_bps), rate(c.tx_bps)),
                ];
                if let Some(pid) = c.pid {
                    r.details
                        .push(format!("PID {pid}  ·  Access: {}", access_for(s, pid)));
                }
            }
            if tab == 3 {
                t.headings[3] = "BIND ADDRESS";
            }
        }
        1 | 4 => {
            if tab == 1 {
                t.columns(&[
                    ("INTERFACE", 18),
                    ("↓ RX", 12),
                    ("↑ TX", 12),
                    ("RECEIVED", 12),
                    ("SENT", 12),
                    ("DROPS", 10),
                    ("ERRORS", 10),
                ]);
            } else {
                t.columns(&[
                    ("INTERFACE", 18),
                    ("RX PACKETS", 16),
                    ("TX PACKETS", 16),
                    ("DROPS", 12),
                    ("ERRORS", 12),
                ]);
            }
            for i in &s.interfaces {
                let mut cells = vec![i.name.clone()];
                if tab == 1 {
                    cells.extend([rate(i.rx_bps), rate(i.tx_bps), bytes(i.rx), bytes(i.tx)]);
                } else {
                    cells.extend([i.rx_packets.to_string(), i.tx_packets.to_string()]);
                }
                cells.extend([i.drops.to_string(), i.errors.to_string()]);
                t.add(cells, Blue);
            }
        }
        2 => {
            t.columns(&[("REMOTE HOST", 35), ("SOCKETS", 10), ("APPLICATIONS", 28)]);
            let mut hosts = BTreeMap::<String, (usize, std::collections::BTreeSet<&str>)>::new();
            for c in &s.connections {
                if matches!(c.state.as_str(), "LISTEN" | "UNCONN") {
                    continue;
                }
                let host = c
                    .remote
                    .parse::<std::net::SocketAddr>()
                    .map(|a| a.ip().to_string())
                    .unwrap_or_else(|_| c.remote.clone());
                let (count, apps) = hosts.entry(host).or_default();
                *count += 1;
                apps.insert(&c.app);
            }
            for (host, (n, apps)) in hosts {
                t.add(
                    vec![
                        host,
                        n.to_string(),
                        apps.into_iter().collect::<Vec<_>>().join(", "),
                    ],
                    Blue,
                );
            }
        }
        _ => {
            t.columns(&[("DIAGNOSTIC", 32), ("VALUE / LIMITATION", 42)]);
            for m in &s.system {
                if m.name.starts_with("Network") {
                    t.metric(&m.name, m.value.clone());
                }
            }
            for c in &s.sources {
                if matches!(
                    c.name.as_str(),
                    "Network" | "Interfaces" | "Sockets" | "TCP rates" | "Packet counters"
                ) {
                    t.metric(&c.name, format!("{} · {}", c.state, c.detail));
                }
            }
        }
    }
}
fn hardware(t: &mut Table, h: &Hardware, tab: usize) {
    if tab == 2 {
        t.metric_rows(&h.sensors);
        return;
    }
    t.columns(&[("RESOURCE", 25), ("READING", 36)]);
    if tab == 1 {
        for (i, &v) in h.cores.iter().enumerate() {
            t.metric(
                &format!("CPU {i:02}"),
                format!(
                    "{:>7}   {}",
                    pct(Some(v)),
                    "▰".repeat((v / 4.).clamp(0., 25.) as usize)
                ),
            );
        }
        return;
    }
    t.metric(
        "Total CPU",
        format!(
            "{} · {} cores · {}",
            pct(h.cpu),
            h.cores.len(),
            h.mhz.map_or_else(dash, |v| format!("{v} MHz"))
        ),
    );
    t.metric(
        "Load · 1 / 5 / 15 min",
        h.load
            .iter()
            .map(|x| format!("{x:.2}"))
            .collect::<Vec<_>>()
            .join("  /  "),
    );
    t.metric(
        "Memory",
        format!(
            "{} / {} · cached {}",
            bytes(h.ram_used),
            bytes(h.ram_total),
            size(h.cached)
        ),
    );
    t.metric(
        "Swap",
        format!("{} / {}", bytes(h.swap_used), bytes(h.swap_total)),
    );
    t.metric("GPU", pct(h.gpu));
    t.metric(
        "VRAM",
        format!("{} / {}", size(h.vram_used), size(h.vram_total)),
    );
    t.metric(
        "Root filesystem",
        format!("{} / {}", size(h.disk_used), size(h.disk_total)),
    );
    t.metric(
        "Disk I/O",
        format!("{} read · {} written", rate(h.read_bps), rate(h.write_bps)),
    );
    t.metric("Uptime", age(h.uptime as i64));
    for m in &h.sensors {
        t.metric(&m.name, m.value.clone());
    }
}

impl App {
    pub(super) fn table(&self) -> Table {
        let mut t = Table {
            empty: "No observations · check coverage [?]",
            ..Default::default()
        };
        let s = &self.update.snapshot;
        let e = &self.update.events;
        let tab = self.tab;
        match self.page {
            0 | 1 => process_table(&mut t, s, tab, self.sort),
            2 => match tab {
                0 => privacy(&mut t, s, e),
                1 => t.events(e, "privacy", "", &[]),
                _ => t.sources(s),
            },
            3 if tab == 6 => t.events(e, "network", "", &[]),
            3 => network(&mut t, s, tab),
            4 => hardware(&mut t, &s.hardware, tab),
            5 => match tab {
                0 => t.metric_rows(&s.system),
                1 => t.events(e, "system", "", &[]),
                2 => t.events(e, "log", "", &[]),
                _ => t.sources(s),
            },
            6 => t.events(
                e,
                if tab == 0 {
                    ""
                } else {
                    [
                        "",
                        "privacy",
                        "network",
                        "process",
                        "system",
                        "monitoring",
                        "log",
                    ][tab]
                },
                "",
                &[],
            ),
            7 => t.events(
                e,
                "detection",
                ["", "notice", "warning", "critical"][tab],
                &self.dismissed,
            ),
            8 if tab == 2 => t.sources(s),
            8 => self.settings_rows(&mut t),
            _ => unreachable!(),
        }
        if !self.query.is_empty() {
            let query = self.query.to_lowercase();
            t.rows.retain(|r| {
                r.cells
                    .iter()
                    .chain(&r.details)
                    .any(|v| v.to_lowercase().contains(&query))
            });
        }
        t
    }
    fn settings_rows(&self, t: &mut Table) {
        let cfg = &self.update.cfg;
        t.columns(&[("SETTING", 28), ("VALUE", 16), ("SCOPE", 48)]);
        if self.tab == 1 {
            let path = config::db_path();
            t.metric("Database", path.display().to_string());
            t.metric(
                "File size",
                size(std::fs::metadata(path).ok().map(|m| m.len())),
            );
            t.metric("History budget", format!("{} GiB", cfg.budget_gib));
            t.metric("Retention", format!("{} days", cfg.retention_days));
            t.metric("Config", config::config_path().display().to_string());
            for kind in [
                "privacy",
                "network",
                "process",
                "detection",
                "action",
                "system",
                "log",
                "monitoring",
                "snapshots",
                "all",
            ] {
                let scope = match kind {
                    "all" => "All events and snapshots",
                    "snapshots" => "All metric and activity snapshots",
                    _ => "Events only · snapshots unaffected",
                };
                t.add(
                    vec!["Clear saved history".into(), kind.into(), scope.into()],
                    Warn,
                );
            }
            return;
        }
        for (name, value, info) in [
            (
                "Privacy",
                cfg.privacy,
                "Capture and input-device observations",
            ),
            ("Network", cfg.network, "Interface and socket observations"),
            (
                "Detailed packet counters",
                cfg.detailed,
                "Kernel diagnostics · no packet contents",
            ),
            (
                "System logs",
                cfg.system_logs,
                "Opt in to local log metadata",
            ),
            (
                "Detection engine",
                cfg.detections,
                "Thresholds, local baselines, threat list",
            ),
            (
                "Desktop notifications",
                cfg.notifications,
                "Notices from the monitoring process",
            ),
            ("Color", cfg.color, "Respect NO_COLOR"),
        ] {
            t.add(
                vec![
                    name.into(),
                    if value { "ON" } else { "OFF" }.into(),
                    info.into(),
                ],
                if value { Good } else { Dim },
            );
        }
        for (name, value, info) in [
            ("Sample interval", cfg.interval, "seconds"),
            ("Storage budget", cfg.budget_gib, "GiB"),
            ("Retention", cfg.retention_days, "days"),
            ("High CPU", cfg.cpu_threshold, "percent"),
            ("High upload", cfg.upload_mib, "MiB/s"),
        ] {
            t.add(vec![name.into(), value.to_string(), info.into()], Blue);
        }
        t.metric(
            "Watched paths",
            format!("{} · edit config", cfg.watch_paths.len()),
        );
        t.metric(
            "Local threat list",
            if cfg.threat_list.is_empty() {
                "Off · edit config".into()
            } else {
                cfg.threat_list.clone()
            },
        );
        t.metric("Config", config::config_path().display().to_string());
    }
}
