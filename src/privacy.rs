//! Linux capture metadata only: PipeWire graph edges and device symlink targets.
use crate::{command, model::*};
use std::collections::HashSet;
use std::fs;
use std::process::Command;
use std::time::{Duration, Instant};

const PIPEWIRE: &str = "PipeWire";
const FDS: &str = "/proc/*/fd";

#[derive(Default)]
pub struct Collector;

impl Collector {
    pub fn sample(&mut self, s: &mut Snapshot, cfg: &Settings, _events: &mut Vec<Event>) {
        if !cfg.privacy {
            return;
        }
        let streams = command::output(Command::new("pw-dump").arg("-N"), 400, 8 << 20)
            .and_then(|graph| capture_streams(s, graph));
        let pw = streams.is_ok();
        match streams {
            Ok(()) => s.source(
                PIPEWIRE,
                "ok",
                "Visible capture links only; ambiguous and virtual sources may be missed.",
            ),
            Err(e) => s.source(
                PIPEWIRE,
                "unavailable",
                format!("{e}. Needs pw-dump, jq 1.6+ and a running PipeWire session."),
            ),
        }
        let fds = scan_devices(s);
        let coverage = |seen| if seen { "partial" } else { "unavailable" };
        s.source(
            "Screen",
            coverage(pw),
            "PipeWire screen sources only; direct compositor and X11 capture are not visible.",
        );
        s.source(
            "System audio",
            coverage(pw),
            "PipeWire sink monitors and playback streams linked to capture clients only.",
        );
        for (name, device) in [("Microphone", "ALSA capture"), ("Camera", "V4L2")] {
            let detail = format!(
                "PipeWire streams: {}; {device} opens: {}. A handle alone does not prove capture.",
                availability(pw),
                availability(fds)
            );
            s.source(name, coverage(pw || fds), detail);
        }
        s.source(
            "Input",
            coverage(fds),
            "Visible input device handles only; an open handle does not prove input was read.",
        );
        s.source(
            "Screenshot",
            "unavailable",
            "No global screenshot audit feed; a single frame can fall between samples.",
        );
        s.source(
            "Clipboard",
            "unavailable",
            "No global audit feed for clipboard readers; clipboard contents are never inspected.",
        );
    }
}

fn availability(available: bool) -> &'static str {
    if available { "sampled" } else { "unavailable" }
}

fn capture_streams(s: &mut Snapshot, graph: Vec<u8>) -> Result<(), String> {
    if graph.iter().all(u8::is_ascii_whitespace) {
        return Err("Empty PipeWire graph".into());
    }
    let rows = command::pipe(
        Command::new("jq").args(["-r", include_str!("privacy/capture.jq")]),
        graph,
        400,
        1 << 20,
    )?;
    let rows = std::str::from_utf8(&rows).map_err(|_| "Invalid PipeWire metadata")?;
    let mut seen = HashSet::new();
    // A stereo capture has two links. Count one use per reader and source.
    for row in rows.lines().filter(|r| seen.insert(*r)) {
        let fields: Vec<_> = row.split('\t').collect();
        let [resource, device, peer, reported, label] = fields[..] else {
            return Err("Invalid PipeWire record".into());
        };
        // Brokered clients may expose the portal's peer PID or a sandbox PID.
        // Never look up a process by a self-reported PID or a conflicting pair.
        let pid = peer
            .parse::<u32>()
            .ok()
            .filter(|&n| n != 0 && (reported.is_empty() || peer == reported));
        let app = match pid.and_then(|n| s.process(n)) {
            Some(process) => process.name.clone(),
            None if !label.is_empty() => format!("{} (reported)", clean(label)),
            None => "Unknown reader".into(),
        };
        s.access.push(Access {
            resource: resource.into(),
            status: "streaming".into(),
            pid,
            app,
            device: clean(device),
            source: PIPEWIRE.into(),
            permission: "unknown".into(),
            since: s.at,
        });
    }
    Ok(())
}

fn clean(label: &str) -> String {
    label.chars().filter(|c| !c.is_control()).collect()
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn device_resource(path: &str) -> Option<&'static str> {
    if path.strip_prefix("/dev/video").is_some_and(digits) {
        return Some("Camera");
    }
    if path.strip_prefix("/dev/input/").is_some_and(|name| {
        name == "mice"
            || ["event", "mouse", "js"]
                .iter()
                .any(|p| name.strip_prefix(p).is_some_and(digits))
    }) {
        return Some("Input");
    }
    // ALSA uses 'c' for capture and 'p' for playback. Mixer controls aren't streams.
    let (card, device) = path
        .strip_prefix("/dev/snd/pcmC")?
        .strip_suffix('c')?
        .split_once('D')?;
    (digits(card) && digits(device)).then_some("Microphone")
}

fn scan_devices(s: &mut Snapshot) -> bool {
    let deadline = Instant::now() + Duration::from_millis(150);
    let mut scanned = 0;
    let mut complete = true;
    'processes: for process in &s.processes {
        if Instant::now() >= deadline {
            complete = false;
            break;
        }
        let Ok(fds) = fs::read_dir(format!("/proc/{}/fd", process.pid)) else {
            continue;
        };
        scanned += 1;
        let mut seen = HashSet::new();
        for fd in fds {
            if Instant::now() >= deadline {
                complete = false;
                break 'processes;
            }
            let Ok(path) = fd.and_then(|e| fs::read_link(e.path())) else {
                continue;
            };
            let Some(resource) = path.to_str().and_then(device_resource) else {
                continue;
            };
            if seen.insert(path.clone()) {
                s.access.push(Access {
                    resource: resource.into(),
                    status: "open".into(),
                    pid: Some(process.pid),
                    app: process.name.clone(),
                    device: path.display().to_string(),
                    source: FDS.into(),
                    permission: "unknown".into(),
                    since: s.at,
                });
            }
        }
    }
    let detail = format!(
        "Scanned {scanned}/{} process FD tables; restricted or transient handles may be invisible.",
        s.processes.len()
    );
    if !complete {
        s.source(FDS, "unavailable", format!("Deadline exceeded. {detail}"));
    } else {
        s.source(
            FDS,
            if scanned == 0 {
                "unavailable"
            } else {
                "partial"
            },
            detail,
        );
    }
    scanned > 0
}

#[cfg(test)]
mod tests;
