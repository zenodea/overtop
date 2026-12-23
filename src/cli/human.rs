use crate::model::*;

// Names, paths and event text are untrusted, including in error messages.
pub(super) fn clean(s: &str) -> String {
    s.replace(|c: char| c.is_control() || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'), "�")
}

fn number<T: ToString>(n: Option<T>) -> String {
    n.map_or_else(|| "-".into(), |n| n.to_string())
}

fn pct(p: Option<f64>) -> String {
    p.map_or_else(|| "-".into(), |p| format!("{p:.1}%"))
}

fn size(n: Option<u64>) -> String {
    let Some(n) = n else { return "-".into() };
    let mut n = n as f64;
    for unit in ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"] {
        if n < 1024.0 {
            return format!("{n:.1}{unit}");
        }
        n /= 1024.0;
    }
    unreachable!()
}

pub(super) fn hardware(h: &Hardware) -> String {
    let mut lines = vec![
        format!(
            "CPU {}  {} MHz  load {:?}  uptime {}s",
            pct(h.cpu),
            number(h.mhz),
            h.load,
            h.uptime
        ),
        format!(
            "Cores {}",
            h.cores
                .iter()
                .map(|v| pct(Some(*v)))
                .collect::<Vec<_>>()
                .join(" ")
        ),
        format!(
            "GPU {}  VRAM {} / {}",
            pct(h.gpu),
            size(h.vram_used),
            size(h.vram_total)
        ),
        format!(
            "RAM {} / {}  cache {}  swap {} / {}",
            size(Some(h.ram_used)),
            size(Some(h.ram_total)),
            size(h.cached),
            size(Some(h.swap_used)),
            size(Some(h.swap_total))
        ),
        format!(
            "Disk {} / {}  read {}/s  write {}/s",
            size(h.disk_used),
            size(h.disk_total),
            size(h.read_bps),
            size(h.write_bps)
        ),
    ];
    lines.extend(h.sensors.iter().map(metric));
    lines.join("\n")
}

pub(super) const PROCESS: &str =
    "    PID     CPU     GPU        RAM     DOWN/s       UP/s     READ/s    WRITE/s  USER  PROCESS";

pub(super) fn process(p: &Process) -> String {
    clean(&format!(
        "{:>7} {:>7} {:>7} {:>10} {:>10} {:>10} {:>10} {:>10}  {}  {}",
        p.pid,
        pct(p.cpu),
        pct(p.gpu),
        size(Some(p.ram)),
        size(p.rx_bps),
        size(p.tx_bps),
        size(p.read_bps),
        size(p.write_bps),
        p.user,
        p.name
    ))
}

pub(super) fn inspect(p: &Process) -> String {
    format!(
        "{PROCESS}\n{}\nExecutable: {}\nParent: {}  start: {}  state: {}  nice: {}  threads: {}\nVirtual: {}  VRAM: {}",
        process(p),
        clean(&p.exe),
        p.ppid,
        p.start,
        clean(&p.state),
        p.nice,
        p.threads,
        size(Some(p.virtual_mem)),
        size(p.vram)
    )
}

pub(super) const BANDWIDTH: &str =
    "INTERFACE        DOWN/s       UP/s    RX TOTAL   TX TOTAL  PACKETS RX/TX  DROPS  ERRORS";

pub(super) fn interface(i: &Interface) -> String {
    clean(&format!(
        "{:<12} {:>10} {:>10}  {:>10} {:>10}  {}/{}  {}  {}",
        i.name,
        size(i.rx_bps),
        size(i.tx_bps),
        size(Some(i.rx)),
        size(Some(i.tx)),
        i.rx_packets,
        i.tx_packets,
        i.drops,
        i.errors
    ))
}

pub(super) const DESTINATIONS: &str = "Observed peer sockets only; bytes are partial counter deltas (- = unknown). New sightings are not confirmed opens.\nFIRST      LAST       SAMPLES    ROWS NEW      DOWN        UP  RX/TX READINGS  SCOPE       NET  PEER  APP";

pub(super) fn destination(d: &Destination) -> String {
    clean(&format!(
        "{:<10} {:<10} {:>7} {:>7} {:>3} {:>9} {:>9}  {:>14}  {:<11} {}  {}  {}",
        d.first_seen,
        d.last_seen,
        d.samples,
        d.observations,
        d.first_sightings,
        size(d.rx_bytes),
        size(d.tx_bytes),
        format!("{}/{}", d.rx_observations, d.tx_observations),
        d.scope,
        d.protocol,
        d.remote,
        if d.app.is_empty() { "-" } else { &d.app }
    ))
}

pub(super) fn connection(c: &Connection) -> String {
    clean(&format!(
        "{} {:<12} {:>7} {:<15} {:>10} {:>10}  {}  {}  {}",
        c.protocol,
        c.state,
        number(c.pid),
        c.app,
        size(c.rx_bps),
        size(c.tx_bps),
        c.local,
        c.remote,
        c.since
    ))
}

pub(super) fn access(a: &Access) -> String {
    clean(&format!(
        "{:<13} {:<10} {:>7} {:<15} {}  {}  {}  {}",
        a.resource,
        a.status,
        number(a.pid),
        a.app,
        a.since,
        a.source,
        a.device,
        a.permission
    ))
}

pub(super) fn metric(m: &Metric) -> String {
    clean(&format!("{}: {}", m.name, m.value))
}

pub(super) fn source(s: &Source) -> String {
    clean(&format!("{:<24} {:<12} {}", s.name, s.state, s.detail))
}

pub(super) fn event(e: &Event) -> String {
    let mut row = format!(
        "{} {:<8} {:<10} {:<12} {:<12} {:>7} {}  {}  {}  {}",
        e.at,
        e.level,
        e.kind,
        e.category().unwrap_or("-"),
        e.action,
        number(e.pid),
        e.app,
        e.resource,
        e.title,
        e.detail
    );
    if e.kind == "process"
        && let Some(p) = &e.process
    {
        row.push_str(&format!(
            " start={} parent={}@{} user={} exe={}",
            e.start,
            p.ppid,
            number(p.parent_start),
            p.user,
            p.exe
        ));
    }
    clean(&row)
}
