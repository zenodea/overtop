//! Shared observations. Unix seconds, byte counts, rates per second, percentages (not fractions).
//! None always means unobserved, not zero. Never store command lines or captured content.
macro_rules! record {
    ($name:ident { $($field:ident: $ty:ty,)* $(; $extra:ident: $ext:ty,)? } $(, $derived:ident)?) => {
        #[derive(Clone, Debug, Default, PartialEq)]
        pub struct $name { $(pub $field: $ty,)* $(pub $extra: Option<$ext>,)? }
        impl $name {
            fn write_base(&self, buf: &mut Vec<u8>) { $(crate::codec::Value::write(&self.$field, buf);)* }
        }
        impl crate::codec::Value for $name {
            fn write(&self, buf: &mut Vec<u8>) {
                self.write_base(buf);
                $(self.$extra.write(buf);)?
            }
            fn read(buf: &mut &[u8]) -> Option<Self> {
                Some(Self {
                    $($field: <$ty as crate::codec::Value>::read(buf)?,)*
                    $($extra: if buf.is_empty() { None } else { Option::<$ext>::read(buf)? },)?
                })
            }
            fn json(&self) -> String {
                format!("{{{}}}", [
                    $(format!("\"{}\":{}", stringify!($field), self.$field.json())),*
                    $(, format!("\"{}\":{}", stringify!($extra), self.$extra.json()))?
                    $(, format!("\"{}\":{}", stringify!($derived), self.$derived().map(String::from).json()))?
                ].join(","))
            }
        }
    }
}

pub(crate) use record;

pub(crate) fn physical(card: &str) -> bool {
    if cfg!(target_os = "macos") {
        return card.starts_with("en");
    }
    std::path::Path::new(&format!("/sys/class/net/{card}/device")).exists()
}

/// What went through the real cards. A VPN or a bridge passes the same bytes on once more.
pub(crate) fn total_net(s: &Snapshot, upload: bool, real: impl Fn(&str) -> bool) -> Option<u64> {
    let any = s.interfaces.iter().any(|i| real(&i.name));
    s.interfaces
        .iter()
        .filter(|i| !i.name.starts_with("lo") && (!any || real(&i.name)))
        .filter_map(|i| if upload { i.tx_bps } else { i.rx_bps })
        .reduce(u64::saturating_add)
}

pub(crate) fn traffic_rate(s: &Snapshot) -> Option<f64> {
    [false, true]
        .into_iter()
        .filter_map(|up| total_net(s, up, physical))
        .map(|v| v as f64)
        .reduce(|a, b| a + b)
}

record!(Process {
    pid: u32, ppid: u32, start: i64, name: String, exe: String, user: String, state: String,
    cpu: Option<f64>, gpu: Option<f64>, ram: u64, virtual_mem: u64, vram: Option<u64>,
    read_bps: Option<u64>, write_bps: Option<u64>, rx_bps: Option<u64>, tx_bps: Option<u64>,
    nice: i32, threads: u32,
});
record!(Hardware {
    cpu: Option<f64>, cores: Vec<f64>, mhz: Option<u64>, gpu: Option<f64>, vram_used: Option<u64>, vram_total: Option<u64>,
    ram_used: u64, ram_total: u64, cached: Option<u64>, swap_used: u64, swap_total: u64,
    disk_used: Option<u64>, disk_total: Option<u64>, read_bps: Option<u64>, write_bps: Option<u64>,
    uptime: u64, load: Vec<f64>, sensors: Vec<Metric>,
});
record!(Metric {
    name: String,
    value: String,
});
record!(Interface {
    name: String, rx: u64, tx: u64, rx_bps: Option<u64>, tx_bps: Option<u64>,
    rx_packets: u64, tx_packets: u64, drops: u64, errors: u64,
});
record!(Connection {
    protocol: String, local: String, remote: String, state: String, pid: Option<u32>, app: String,
    rx_bps: Option<u64>, tx_bps: Option<u64>, since: i64,
});
// Separate from Connection: keep OVL1 snapshots and the live socket compatible.
record!(DestinationTick {
    at: i64, previous: Option<i64>, peers: Vec<Peer>,
});
record!(Peer {
    app: String, protocol: String, remote: String, since: i64,
    rx_bytes: Option<u64>, tx_bytes: Option<u64>,
});
record!(Destination {
    app: String, protocol: String, remote: String, scope: String,
    first_seen: i64, last_seen: i64, samples: u64, observations: u64, first_sightings: u64,
    rx_bytes: Option<u64>, tx_bytes: Option<u64>, rx_observations: u64, tx_observations: u64,
});
// Only include observed sessions or grants. status: streaming, open, granted, or unknown.
record!(Access {
    resource: String, status: String, pid: Option<u32>, app: String, device: String, source: String,
    permission: String, since: i64,
});
// Source state: ok, partial, unavailable, disabled. Include the reason or limitations in detail.
record!(Source {
    name: String,
    state: String,
    detail: String,
});
record!(Snapshot {
    at: i64, hardware: Hardware, processes: Vec<Process>, interfaces: Vec<Interface>,
    connections: Vec<Connection>, access: Vec<Access>, sources: Vec<Source>, system: Vec<Metric>,
});
record!(ProcessMeta {
    exe: String, user: String, ppid: u32, parent_start: Option<i64>,
});
// kind: privacy, network, process, system, log, detection, monitoring, action.
// level: info, notice, warning, critical. action: started, stopped, opened, closed, ...
record!(Event {
    at: i64, kind: String, action: String, level: String, resource: String,
    pid: Option<u32>, start: i64, app: String, title: String, detail: String,
    access_status: String, observed_since: Option<i64>,
    ; process: ProcessMeta,
}, category);

impl Snapshot {
    pub fn source(&mut self, name: &str, state: &str, detail: impl Into<String>) {
        self.sources.push(Source {
            name: name.into(),
            state: state.into(),
            detail: detail.into(),
        });
    }
    pub fn process(&self, pid: u32) -> Option<&Process> {
        self.processes.iter().find(|p| p.pid == pid)
    }
}

impl ProcessMeta {
    pub fn new(p: &Process, parent_start: Option<i64>) -> Self {
        Self {
            exe: p.exe.clone(),
            user: p.user.clone(),
            ppid: p.ppid,
            parent_start: parent_start
                .filter(|&start| p.ppid != 0 && p.pid != p.ppid && start > 0 && start <= p.start),
        }
    }
}

impl Event {
    // Derive from stable rule identifiers so old recordings need no migration.
    pub fn category(&self) -> Option<&'static str> {
        match (self.kind.as_str(), self.action.as_str()) {
            ("monitoring", _) => Some("monitoring"),
            ("detection", "threshold" | "anomaly") => Some("performance"),
            ("detection", "first_seen" | "overlap") => Some("privacy"),
            ("detection", _) => Some("security"),
            _ => None,
        }
    }

    // Keep the original data column readable by older versions; extras live beside it.
    pub(crate) fn encode_base(&self) -> Vec<u8> {
        let mut data = b"OVL1".to_vec();
        self.write_base(&mut data);
        data
    }

    pub fn new(at: i64, kind: &str, action: &str, title: impl Into<String>) -> Self {
        Self {
            at,
            kind: kind.into(),
            action: action.into(),
            level: "info".into(),
            title: title.into(),
            ..Self::default()
        }
    }
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub interval: u64, // seconds, 1..60
    pub budget_gib: u64,
    pub retention_days: u64,
    pub privacy: bool,
    pub network: bool,
    pub detailed: bool, // optional packet counters, no payloads
    pub system_logs: bool,
    pub watch_paths: Vec<String>,
    pub detections: bool,
    pub notifications: bool,
    pub cpu_threshold: u64,
    pub upload_mib: u64,
    pub threat_list: String,
    pub color: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            interval: 2,
            budget_gib: 5,
            retention_days: 90,
            privacy: true,
            network: true,
            detailed: false,
            system_logs: false,
            watch_paths: vec![],
            detections: true,
            notifications: false,
            cpu_threshold: 90,
            upload_mib: 10,
            threat_list: String::new(),
            color: true,
        }
    }
}
