use super::*;

fn sample(at: i64) -> Snapshot {
    let mut s = Snapshot {
        at,
        processes: vec![Process {
            pid: 11,
            name: "Meeting".into(),
            start: 15,
            ..Process::default()
        }],
        access: vec![Access {
            resource: "Microphone".into(),
            source: "PipeWire".into(),
            pid: Some(11),
            status: "streaming".into(),
            since: at,
            ..Access::default()
        }],
        connections: vec![Connection {
            pid: Some(11),
            remote: "[2001:db8::1]:443".into(),
            protocol: "TCP".into(),
            state: "ESTABLISHED".into(),
            ..Connection::default()
        }],
        ..Snapshot::default()
    };
    s.source("PipeWire", "ok", "");
    s.source("Microphone", "partial", "");
    s.source("Sockets", "ok", "");
    s
}

fn tick(engine: &mut Engine, s: &mut Snapshot) -> Vec<Event> {
    let mut events = vec![];
    engine.update(s, &Settings::default(), &mut events);
    events
}

#[test]
fn compares_only_after_baseline_and_preserves_duration() {
    let mut engine = Engine::new(&[]);
    let first = tick(&mut engine, &mut sample(100));
    assert_eq!(first.len(), 3);
    assert_eq!(first[0].kind, "process");
    assert_eq!(first[0].action, "observed");
    assert_eq!(first[1].action, "observed");
    assert_eq!(first[2].action, "first_seen");
    let mut s = sample(102);
    assert!(tick(&mut engine, &mut s).is_empty());
    assert_eq!(s.access[0].since, 100);
    s.at = 104;
    s.access.clear();
    s.connections.clear();
    let end = tick(&mut engine, &mut s);
    assert_eq!(end.len(), 2);
    let stop = end.iter().find(|e| e.action == "stopped").unwrap();
    assert_eq!(
        (stop.pid, stop.start, stop.app.as_str()),
        (Some(11), 15, "Meeting")
    );
    assert!(stop.detail.contains("4s"));
    assert!(end.iter().any(|e| e.action == "closed"));
    let next = tick(&mut engine, &mut sample(106));
    assert!(next.iter().any(|e| e.action == "started"));
    assert!(next.iter().any(|e| e.action == "opened"));
    assert!(!next.iter().any(|e| e.kind == "detection"));
    let mut renamed = sample(108);
    renamed.processes[0].name = "Renamed".into();
    let events = tick(&mut engine, &mut renamed);
    assert!(!events.iter().any(|e| e.kind == "privacy"));
    assert_eq!(renamed.access[0].since, 106);
}

#[test]
fn outage_and_sleep_are_not_exits_or_new_starts() {
    let mut engine = Engine::new(&[]);
    tick(&mut engine, &mut sample(100));
    let mut outage = sample(102);
    outage.access.clear();
    outage.connections.clear();
    outage.sources[0].state = "unavailable".into();
    outage.sources[2].state = "partial".into();
    let events = tick(&mut engine, &mut outage);
    assert_eq!(events.len(), 2);
    assert!(events.iter().all(|e| e.action == "degraded"));
    let restored = tick(&mut engine, &mut sample(104));
    assert!(restored.iter().any(|e| e.action == "observed"));
    assert!(!restored.iter().any(|e| e.kind == "network"));
    let mut wake = sample(200);
    wake.processes[0].start = 150;
    let events = tick(&mut engine, &mut wake);
    assert_eq!(events.len(), 3);
    assert!(events.iter().any(|e| e.action == "gap"));
    assert!(
        !events
            .iter()
            .any(|e| matches!(e.action.as_str(), "stopped" | "started"))
    );
    assert!(events.iter().any(|e| e.action == "observed"));
}

#[test]
fn disabling_sources_is_not_a_stop() {
    let mut engine = Engine::new(&[]);
    tick(&mut engine, &mut sample(100));
    let off = Settings {
        network: false,
        privacy: false,
        ..Settings::default()
    };
    let mut events = Vec::new();
    engine.update(&mut sample(102), &off, &mut events);
    assert!(events.is_empty());
    let resumed = tick(&mut engine, &mut sample(104));
    assert_eq!(resumed.len(), 1);
    assert_eq!(resumed[0].action, "observed");
}

#[test]
fn tracks_pid_reuse_and_ignores_own_children() {
    let mut engine = Engine::new(&[]);
    tick(&mut engine, &mut sample(100));
    let mut s = sample(102);
    s.processes[0].start = 101;
    s.processes.push(Process {
        pid: 999,
        ppid: std::process::id(),
        name: "pw-dump".into(),
        ..Process::default()
    });
    let events = tick(&mut engine, &mut s);
    assert_eq!(s.access[0].since, 102);
    for kind in ["privacy", "process", "network"] {
        assert!(events.iter().any(|e| e.kind == kind
            && e.start == 15
            && matches!(e.action.as_str(), "stopped" | "closed")));
        assert!(events.iter().any(|e| e.kind == kind
            && e.start == 101
            && matches!(e.action.as_str(), "started" | "opened")));
    }
    assert!(!events.iter().any(|e| e.pid == Some(999)));
}

#[test]
fn lifecycle_keeps_identity_through_exec_reuse_and_gaps() {
    let mut engine = Engine::new(&[]);
    let mut s = sample(100);
    s.source("Processes", "ok", "");
    s.processes[0].ppid = 8;
    s.processes[0].exe = "/bin/app".into();
    s.processes[0].user = "501".into();
    s.processes.push(Process {
        pid: 8,
        start: 12,
        ..Process::default()
    });
    let first = tick(&mut engine, &mut s);
    let meta = first[0].process.as_ref().unwrap();
    assert_eq!((meta.ppid, meta.parent_start), (8, Some(12)));
    assert_eq!(
        first
            .iter()
            .find(|e| e.kind == "privacy")
            .unwrap()
            .process
            .as_ref(),
        Some(meta)
    );
    s.at += 2;
    assert!(tick(&mut engine, &mut s).is_empty());
    s.at += 2;
    s.processes[0].exe = "/bin/other".into();
    let changed = tick(&mut engine, &mut s);
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0].action, "changed");
    s.at += 2;
    s.processes[0].start = 105;
    s.processes[0].exe.clear();
    let events = tick(&mut engine, &mut s);
    let stopped = events
        .iter()
        .find(|e| e.kind == "process" && e.action == "stopped")
        .unwrap();
    assert_eq!((stopped.start, stopped.observed_since), (15, Some(100)));
    let old = stopped.process.as_ref().unwrap();
    assert_eq!((old.exe.as_str(), old.user.as_str()), ("/bin/other", "501"));
    assert_eq!(old.parent_start, Some(12));
    s.at += 2;
    s.processes[1].start = 107;
    let events = tick(&mut engine, &mut s);
    let child = events
        .iter()
        .find(|e| e.kind == "process" && e.pid == Some(11))
        .unwrap();
    assert_eq!(child.process.as_ref().unwrap().parent_start, None);
    s.at += 2;
    s.sources.last_mut().unwrap().state = "unavailable".into();
    s.processes.clear();
    assert!(
        !tick(&mut engine, &mut s)
            .iter()
            .any(|e| e.kind == "process")
    );
}

#[test]
fn history_and_same_process_only() {
    let history = tick(&mut Engine::new(&[]), &mut sample(100));
    let mut engine = Engine::new(&history[..2]);
    let mut s = sample(104);
    s.processes.push(Process {
        pid: 12,
        start: 16,
        name: "Meeting".into(),
        tx_bps: Some(2048),
        ..Process::default()
    });
    assert!(
        !tick(&mut engine, &mut s)
            .iter()
            .any(|e| e.kind == "detection")
    );
    s.at += 2;
    s.processes[0].tx_bps = Some(4096);
    let events = tick(&mut engine, &mut s);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].action, "overlap");
    assert!(events[0].detail.contains("4096 B/s"));
    assert!(events[0].detail.contains("unknown"));
    s.at += 2;
    assert!(tick(&mut engine, &mut s).is_empty());
}

#[test]
fn rolling_anomalies_require_history_and_thresholds_do_not_repeat() {
    let mut engine = Engine::new(&[]);
    let mut s = sample(100);
    s.access.clear();
    s.processes[0].cpu = Some(1.0);
    s.processes[0].tx_bps = Some(0);
    s.interfaces = vec![Interface {
        name: "wlan0".into(),
        tx_bps: Some(0),
        ..Interface::default()
    }];
    for i in 0..10 {
        let events = tick(&mut engine, &mut s);
        if i == 0 {
            assert_eq!(events.len(), 1);
            assert_eq!(events[0].action, "observed");
        } else {
            assert!(events.is_empty());
        }
        s.at += 2;
    }
    // A short burst is not worth a word, and is not learned from either.
    let quiet = |engine: &mut Engine, s: &mut Snapshot, n| {
        for _ in 0..n {
            assert!(tick(engine, s).is_empty());
            s.at += 2;
        }
    };
    s.processes[0].cpu = Some(80.0);
    quiet(&mut engine, &mut s, 4);
    s.processes[0].cpu = Some(1.0);
    quiet(&mut engine, &mut s, 1);
    // The card carries what the app sends, so only the app is named.
    s.processes[0].cpu = Some(80.0);
    s.processes[0].tx_bps = Some(3 << 20);
    s.interfaces[0].tx_bps = Some(3 << 20);
    quiet(&mut engine, &mut s, 5);
    let events = tick(&mut engine, &mut s);
    assert_eq!(events.len(), 2);
    for e in &events {
        assert!(e.action == "anomaly" && e.app == "Meeting");
        assert!(e.detail.contains("recent mean"));
    }
    s.hardware.cpu = Some(95.0);
    s.processes[0].tx_bps = Some(12 << 20);
    s.at += 2;
    quiet(&mut engine, &mut s, 5);
    let events = tick(&mut engine, &mut s);
    assert_eq!(events.len(), 2);
    assert!(
        events
            .iter()
            .all(|e| e.action == "threshold" && e.level == "warning")
    );
    for _ in 0..160 {
        s.at += 2;
        assert!(tick(&mut engine, &mut s).is_empty());
    }
}

#[test]
fn local_ip_list_exact_only_and_disabled_rules_preserve_other_events() {
    let path = std::env::temp_dir().join(format!("overtop-ips-{}-{}", std::process::id(), now()));
    use std::io::Write;
    std::fs::File::create_new(&path)
        .unwrap()
        .write_all(b"# blocked\n2001:db8::1 # test\n192.0.2.1\n")
        .unwrap();
    let mut cfg = Settings {
        threat_list: path.to_str().unwrap().into(),
        ..Settings::default()
    };
    let mut s = sample(100);
    s.access.clear();
    s.connections.push(Connection {
        remote: "192.0.2.10:443".into(),
        ..Connection::default()
    });
    let mut events = vec![Event::new(100, "log", "read", "untouched")];
    let mut engine = Engine::new(&[]);
    engine.update(&mut s, &cfg, &mut events);
    std::fs::remove_file(&path).unwrap();
    assert_eq!(events.len(), 3);
    assert_eq!(events[0].title, "untouched");
    assert_eq!(events[2].action, "ip_match");
    assert_eq!(events[2].resource, "2001:db8::1");
    cfg.detections = false;
    let mut disabled = sample(102);
    disabled.hardware.cpu = Some(100.);
    let mut events = vec![];
    engine.update(&mut disabled, &cfg, &mut events);
    assert!(!events.iter().any(|e| e.kind == "detection"));
    assert!(events.iter().any(|e| e.kind == "privacy"));
}
