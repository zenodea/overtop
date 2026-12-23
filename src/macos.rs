//! macOS metadata collectors. No command lines, TCC database access, or capture APIs.
use crate::model::*;
use std::{collections::HashMap, process::Command, time::Instant};

mod hardware;
mod indicators;
mod network;
mod privacy;
mod processes;
mod sensors;
mod system;
#[path = "system/watch.rs"]
mod watch;

pub(crate) use processes::identity;

#[derive(Default)]
pub struct Collector {
    cpu: Vec<[u32; 4]>,
    io: HashMap<(u32, i64), [u64; 2]>,
    drives: HashMap<String, [u64; 2]>,
    network: network::Network,
    system: system::System,
    sensors: sensors::Sensors,
    clipboard: privacy::Clipboard,
    indicators: indicators::Indicators,
    last: Option<Instant>,
}

impl Collector {
    pub(crate) fn destinations(&self) -> &DestinationTick {
        &self.network.destinations
    }

    pub fn sample(&mut self, s: &mut Snapshot, cfg: &Settings, events: &mut Vec<Event>) {
        let now = Instant::now();
        let elapsed = self
            .last
            .replace(now)
            .map(|last| (now - last).as_secs_f64());
        processes::sample(s, &mut self.io, elapsed);
        hardware::sample(s, &mut self.cpu, &mut self.drives, elapsed);
        s.hardware.sensors = self.sensors.sample();
        self.network.sample(s, cfg, elapsed);
        let uses = self.indicators.sample(cfg.privacy);
        privacy::sample(s, cfg.privacy, uses);
        self.clipboard.sample(s, cfg.privacy, events);
        self.system.sample(s, cfg, events);
    }
}

fn output(program: &str, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new(program);
    cmd.args(args).env("LC_ALL", "C").env("TZ", "UTC0");
    crate::command::output(&mut cmd, 300, 4 * 1024 * 1024)
        .map(|out| String::from_utf8_lossy(&out).into_owned())
}

fn rate(current: u64, previous: u64, elapsed: Option<f64>) -> Option<u64> {
    let seconds = elapsed.filter(|&n| n > 0.0)?;
    Some((current.checked_sub(previous)? as f64 / seconds).round() as u64)
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn local_process_matches_guarded_identity() {
    let mut s = Snapshot {
        at: now(),
        ..Snapshot::default()
    };
    let cfg = Settings {
        privacy: false,
        network: false,
        ..Settings::default()
    };
    Collector::default().sample(&mut s, &cfg, &mut vec![]);
    let p = s
        .process(std::process::id())
        .expect("ps should list this test process");
    let (ppid, _, start, exe, nice) = identity(p.pid).unwrap();
    assert_eq!((ppid, start, &exe, nice), (p.ppid, p.start, &p.exe, p.nice));
    assert!(s.hardware.ram_total > 0);
    assert!(s.access.is_empty() && s.interfaces.is_empty() && s.connections.is_empty());
}
