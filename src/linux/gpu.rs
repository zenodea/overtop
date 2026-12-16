//! Prefer driver-wide sysfs counters. DRM fdinfo only covers visible clients.
use super::{entries, number, text};
use crate::model::Snapshot;
use std::{
    collections::{HashMap, hash_map::Entry},
    fs,
    path::Path,
};

pub(super) type Clients = HashMap<(String, u64), Client>;

pub(super) struct Client {
    owner: Option<u32>,
    vram: Option<u64>,
    engines: HashMap<String, Engine>,
}

struct Engine {
    busy: u64,
    total_cycles: Option<u64>, // absent for the nanosecond ABI
    capacity: u64,
}

impl Engine {
    fn percent(&self, prev: &Self, elapsed: f64) -> Option<f64> {
        let total = match (self.total_cycles, prev.total_cycles) {
            (Some(now), Some(old)) => now.checked_sub(old)? as f64,
            (None, None) => elapsed * 1e9,
            _ => return None,
        };
        let dt = self.busy.checked_sub(prev.busy)?;
        (total > 0.).then(|| 100. * dt as f64 / (total * self.capacity as f64))
    }
}

fn bytes(value: &str) -> Option<u64> {
    let mut parts = value.split_whitespace();
    let n: u64 = parts.next()?.parse().ok()?;
    n.checked_mul(match parts.next() {
        Some("KiB") => 1024,
        Some("MiB") => 1024 * 1024,
        Some("B") | None => 1,
        _ => return None,
    })
}

fn record(clients: &mut Clients, pid: u32, raw: &str) {
    let data: HashMap<_, _> = raw
        .lines()
        .filter_map(|line| {
            let (key, value) = line.strip_prefix("drm-")?.split_once(':')?;
            Some((key, value.trim()))
        })
        .collect();
    let Some(device) = data.get("pdev").or_else(|| data.get("driver")) else {
        return;
    };
    let Some(id) = data.get("client-id").and_then(|v| number(v)) else {
        return;
    };
    let slot = match clients.entry((device.to_string(), id)) {
        Entry::Occupied(mut e) => {
            // dup() and fork() can expose the same client on multiple FDs or PIDs.
            if e.get().owner != Some(pid) {
                e.get_mut().owner = None;
            }
            return;
        }
        Entry::Vacant(e) => e,
    };
    let mut engines = HashMap::new();
    let mut resident = None;
    let mut allocated = None;
    for (&key, &value) in &data {
        // Don't label integrated graphics' system RAM as dedicated VRAM.
        if let Some(region) = key
            .strip_prefix("resident-")
            .or_else(|| key.strip_prefix("memory-"))
        {
            if (region.starts_with("vram") || region.starts_with("local"))
                && let Some(n) = bytes(value)
            {
                let sum = if key.starts_with("resident-") {
                    &mut resident
                } else {
                    &mut allocated
                };
                *sum.get_or_insert(0) += n;
            }
            continue;
        }
        let Some(busy) = number(value) else { continue };
        let (name, total_cycles) = if let Some(name) = key.strip_prefix("engine-")
            && value.ends_with(" ns")
        {
            (name, None)
        } else if let Some(name) = key.strip_prefix("cycles-")
            && !data.contains_key(format!("engine-{name}").as_str())
            && let Some(total) = data
                .get(format!("total-cycles-{name}").as_str())
                .and_then(|v| number(v))
        {
            (name, Some(total))
        } else {
            continue;
        };
        let capacity = data
            .get(format!("engine-capacity-{name}").as_str())
            .and_then(|v| number(v))
            .unwrap_or(1)
            .max(1);
        engines.insert(
            name.to_owned(),
            Engine {
                busy,
                total_cycles,
                capacity,
            },
        );
    }
    slot.insert(Client {
        owner: Some(pid),
        vram: resident.or(allocated),
        engines,
    });
}

fn scan(s: &Snapshot) -> Clients {
    let mut clients = Clients::new();
    let mut budget = 65_536;
    for p in &s.processes {
        for fd in entries(format!("/proc/{}/fd", p.pid)).take(4096) {
            if budget == 0 {
                return clients;
            }
            budget -= 1;
            if fs::read_link(fd.path()).is_ok_and(|v| v.starts_with("/dev/dri")) {
                let info = format!(
                    "/proc/{}/fdinfo/{}",
                    p.pid,
                    fd.file_name().to_string_lossy()
                );
                if let Ok(data) = fs::read_to_string(info) {
                    record(&mut clients, p.pid, &data);
                }
            }
        }
    }
    clients
}

fn usage(s: &mut Snapshot, now: &Clients, old: &Clients, elapsed: f64) -> Option<f64> {
    let mut global = HashMap::new();
    let mut per_pid = HashMap::new();
    for (key, client) in now {
        if let (Some(pid), Some(bytes)) = (client.owner, client.vram)
            && let Some(p) = s.processes.iter_mut().find(|p| p.pid == pid)
        {
            *p.vram.get_or_insert(0) += bytes;
        }
        let Some(prev) = old.get(key) else { continue };
        for (name, engine) in &client.engines {
            let Some(pct) = prev
                .engines
                .get(name)
                .and_then(|e| engine.percent(e, elapsed))
            else {
                continue;
            };
            *global.entry((&key.0, name)).or_insert(0.) += pct;
            if let Some(pid) = client.owner
                && prev.owner == Some(pid)
            {
                *per_pid.entry((pid, &key.0, name)).or_insert(0.) += pct;
            }
        }
    }
    // Engines may run concurrently: report the busiest rather than summing them.
    for ((pid, _, _), pct) in per_pid {
        if let Some(p) = s.processes.iter_mut().find(|p| p.pid == pid) {
            p.gpu = Some(p.gpu.unwrap_or_default().max(pct).min(100.));
        }
    }
    global.into_values().reduce(f64::max).map(|v| v.min(100.))
}

pub(super) fn sample(s: &mut Snapshot, old: &Clients, elapsed: f64) -> Clients {
    let h = &mut s.hardware;
    for card in entries("/sys/class/drm") {
        if card
            .file_name()
            .to_str()
            .and_then(|v| v.strip_prefix("card")?.parse::<u32>().ok())
            .is_none()
        {
            continue;
        }
        let read = |file: &str| number(&text(card.path().join("device").join(file))?);
        if let Some(pct) = read("gpu_busy_percent").filter(|v| *v <= 100) {
            h.gpu = Some(h.gpu.unwrap_or_default().max(pct as f64));
        }
        if let (Some(total), Some(used)) = (read("mem_info_vram_total"), read("mem_info_vram_used"))
            && total > 0
        {
            *h.vram_total.get_or_insert(0) += total;
            *h.vram_used.get_or_insert(0) += used;
        }
    }
    let clients = if Path::new("/dev/dri").is_dir() {
        scan(s)
    } else {
        Clients::new()
    };
    let peak = usage(s, &clients, old, elapsed);
    let method = if s.hardware.gpu.is_some() {
        "Driver busy (sysfs)"
    } else {
        s.hardware.gpu = peak;
        "Estimated busiest visible DRM engine"
    };
    let supported = clients
        .values()
        .any(|c| !c.engines.is_empty() || c.vram.is_some());
    if s.hardware.gpu.is_none() && s.hardware.vram_total.is_none() && !supported {
        s.source(
            "GPU",
            "unavailable",
            "No readable driver or DRM client counters",
        );
    } else {
        s.source("GPU", "partial", format!("{method}; {} visible DRM clients. Bounded scan; process estimates omit shared/hidden clients. VRAM only where driver reports it.", clients.len()));
    }
    clients
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Process;

    #[test]
    fn xe_cycles_ignore_shared_ram_and_ambiguous_owners() {
        let before =
            "drm-driver: xe\ndrm-client-id: 2\ndrm-cycles-rcs: 42\ndrm-total-cycles-rcs: 500\n";
        let after = "drm-driver: xe\ndrm-client-id: 2\ndrm-cycles-rcs: 62\ndrm-total-cycles-rcs: 600\ndrm-resident-system: 5 MiB";
        let mut old = Clients::new();
        let mut new = Clients::new();
        record(&mut old, 9, before);
        record(&mut new, 9, after);
        record(&mut new, 10, after);
        let mut s = Snapshot::default();
        s.processes.push(Process {
            pid: 9,
            ..Process::default()
        });
        assert_eq!(usage(&mut s, &new, &old, 2.), Some(20.));
        assert_eq!(s.processes[0].gpu, None);
        assert_eq!(s.processes[0].vram, None);
    }

    #[test]
    fn nanosecond_engine_capacity_and_vram_deduplicate_descriptors() {
        let before = "drm-pdev: 0000:01:00.0\ndrm-client-id: 1\ndrm-engine-render: 0 ns";
        let after = "drm-pdev: 0000:01:00.0\ndrm-client-id: 1\ndrm-engine-render: 500000000 ns\ndrm-engine-capacity-render: 2\ndrm-memory-vram: 2 MiB\ndrm-resident-vram: 500 KiB";
        let mut old = Clients::new();
        let mut new = Clients::new();
        record(&mut old, 9, before);
        record(&mut new, 9, after);
        record(&mut new, 9, after);
        let mut s = Snapshot::default();
        s.processes.push(Process {
            pid: 9,
            ..Process::default()
        });
        assert_eq!(usage(&mut s, &new, &old, 2.), Some(12.5));
        assert_eq!(s.processes[0].gpu, Some(12.5));
        assert_eq!(s.processes[0].vram, Some(500 * 1024));
    }
}
