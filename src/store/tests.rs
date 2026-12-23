use super::*;
use crate::model::Process;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "overtop-store-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn path(&self) -> PathBuf {
        self.0.join("history/db.sqlite3")
    }
    fn writer(&self) -> Store {
        Store::open(&self.path(), true).unwrap()
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn snapshot(at: i64) -> Snapshot {
    Snapshot {
        at,
        processes: vec![Process {
            pid: 9,
            name: "Éditeur 🎤".into(),
            ..Process::default()
        }],
        ..Snapshot::default()
    }
}

#[test]
fn category_filters_before_limit_and_ignores_misleading_titles() {
    let dir = Temp::new();
    let mut db = dir.writer();
    let events = [
        Event::new(10, "detection", "ip_match", "Remote match"),
        Event::new(11, "detection", "threshold", "security"),
    ];
    db.save(&snapshot(11), &events, &Settings::default())
        .unwrap();
    let rows = db
        .filtered_events((0, 11), "detection", "", "", Some("security"), 1)
        .unwrap();
    assert_eq!(rows, events[..1]);
}

#[test]
fn wal_readonly_and_filters() {
    let dir = Temp::new();
    let path = dir.path();
    assert!(Store::open(&path, false).is_err());
    assert!(!path.exists());
    let mut writer = dir.writer();
    assert_eq!(
        fs::metadata(path.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let mut reader = Store::open(&path, false).unwrap();
    let cfg = Settings::default();
    assert!(reader.clear("all").is_err());
    assert!(reader.save(&snapshot(1), &[], &cfg).is_err());
    reader.db.exec("BEGIN", &[]).unwrap();
    assert_eq!(reader.snapshot(10).unwrap(), None);
    let mut first = Event::new(10, "privacy", "opened", "Microphone");
    first.level = "warning".into();
    first.app = "Éditeur".into();
    first.detail = "name: ' OR 1=1; --".into();
    let events = [
        first.clone(),
        Event::new(10, "privacy", "closed", "Screen"),
        Event::new(11, "network", "started", "Connection"),
    ];
    writer.save(&snapshot(11), &events, &cfg).unwrap();
    // A pinned WAL reader can finish its old view without blocking publication.
    assert_eq!(reader.snapshot(11).unwrap(), None);
    reader.db.exec("COMMIT", &[]).unwrap();
    assert_eq!(reader.snapshot(11).unwrap(), Some(snapshot(11)));
    assert_eq!(
        reader.events(10, 11, "", "", 3).unwrap(),
        events.iter().rev().cloned().collect::<Vec<_>>()
    );
    assert_eq!(
        reader.events(10, 10, "privacy", "", 1).unwrap(),
        vec![events[1].clone()]
    );
    assert_eq!(
        reader.events(10, 10, "privacy", "éDI", 1).unwrap(),
        vec![first.clone()]
    );
    assert_eq!(
        reader
            .events_with_level(10, 11, "", "", "warning", 1)
            .unwrap(),
        vec![first]
    );
    assert!(
        reader
            .events(10, 11, "' OR 1=1; --", "", 1)
            .unwrap()
            .is_empty()
    );
    assert!(reader.events(10, 11, "", "", 0).unwrap().is_empty());
    assert_eq!(reader.after(10).unwrap(), Some(snapshot(11)));
    assert!(reader.after(11).unwrap().is_none());
    let audit = Event::new(12, "action", "pause", "Test action");
    Store::audit(&path, &audit).unwrap();
    assert_eq!(reader.events(0, 12, "action", "", 1).unwrap(), vec![audit]);
    drop(reader);
    drop(writer);
    assert_eq!(
        Store::open(&path, false).unwrap().snapshot(12).unwrap(),
        Some(snapshot(11))
    );
}

#[test]
fn lifecycle_mixed_versions_stream_filter_and_clear() {
    let dir = Temp::new();
    let cfg = Settings::default();
    let legacy = Event::new(1, "process", "started", "old");
    {
        let store = dir.writer();
        store.db.exec("DROP TABLE events", &[]).unwrap();
        store
            .db
            .exec(
                "CREATE TABLE events(at INTEGER, kind TEXT, level TEXT, data BLOB)",
                &[],
            )
            .unwrap();
        store
            .db
            .exec(
                "INSERT INTO events VALUES(1,'process','info',?)",
                &[Blob(&legacy.encode_base())],
            )
            .unwrap();
    }
    let reader = Store::open(&dir.path(), false).unwrap();
    assert_eq!(
        reader.events(0, 2, "", "", 2).unwrap(),
        std::slice::from_ref(&legacy)
    );
    drop(reader);
    let mut store = dir.writer();
    let mut event = Event::new(2, "process", "started", "new");
    event.process = Some(ProcessMeta {
        exe: "/bin/Editor".into(),
        user: "501".into(),
        ppid: 90,
        parent_start: Some(1),
    });
    assert_eq!(Event::decode(&event.encode()), Some(event.clone()));
    store
        .save(&snapshot(2), std::slice::from_ref(&event), &cfg)
        .unwrap();
    let reader = Store::open(&dir.path(), false).unwrap();
    assert_eq!(
        reader.events(0, 2, "", "", 2).unwrap(),
        [event.clone(), legacy]
    );
    assert_eq!(
        reader.events(0, 2, "process", "editor", 1).unwrap(),
        [event.clone()]
    );
    let mut rows = reader
        .db
        .query("SELECT data FROM events WHERE at=2", &[])
        .unwrap();
    assert_eq!(rows.next_blob().unwrap().unwrap(), event.encode_base());
    drop(rows);
    let mut n = 0;
    reader
        .visit_events(0, 2, "process", |e| {
            n += 1;
            assert_eq!(e, event);
            false
        })
        .unwrap();
    assert_eq!(n, 1);
    store
        .db
        .exec("UPDATE events SET process_meta=x'00' WHERE at=2", &[])
        .unwrap();
    assert!(reader.events(0, 2, "", "", 2).is_err());
    store.clear("process").unwrap();
    assert!(reader.events(0, 2, "", "", 2).unwrap().is_empty());
}

#[test]
fn sampling_time_travel_and_cleanup() {
    let dir = Temp::new();
    let mut store = dir.writer();
    let cfg = Settings {
        retention_days: 8,
        ..Settings::default()
    };
    for (at, kind) in [
        (0, ""),
        (1, "network"),
        (2, "process"),
        (5, "privacy"),
        (10, ""),
        (15, ""),
        (61, ""),
        (901, ""),
    ] {
        let events = (!kind.is_empty()).then(|| Event::new(at, kind, "opened", "test"));
        store.save(&snapshot(at), events.as_slice(), &cfg).unwrap();
    }
    assert_eq!(
        store.series(0, 901, 3).unwrap(),
        vec![snapshot(15), snapshot(61), snapshot(901)]
    );
    assert_eq!(store.snapshot(4).unwrap(), Some(snapshot(0)));
    assert_eq!(store.snapshot(5).unwrap(), Some(snapshot(5)));
    store.save(&snapshot(DAY + 20), &[], &cfg).unwrap();
    assert_eq!(
        store.series(0, DAY, 5).unwrap(),
        vec![snapshot(0), snapshot(61), snapshot(901)]
    );
    store.save(&snapshot(7 * DAY + 62), &[], &cfg).unwrap();
    assert_eq!(
        store.series(0, DAY, 5).unwrap(),
        vec![snapshot(0), snapshot(901)]
    );
    store.save(&snapshot(8 * DAY + 2), &[], &cfg).unwrap();
    assert_eq!(store.snapshot(900).unwrap(), None);
    assert_eq!(store.events(0, 10, "", "", 10).unwrap().len(), 2);
    store.clear("process").unwrap();
    assert_eq!(store.events(0, 10, "", "", 10).unwrap().len(), 1);
    store.clear("snapshots").unwrap();
    assert_eq!(store.snapshot(i64::MAX).unwrap(), None);
    assert_eq!(store.events(0, 10, "", "", 10).unwrap().len(), 1);
    store.save(&snapshot(8 * DAY + 3), &[], &cfg).unwrap();
    assert!(store.snapshot(i64::MAX).unwrap().is_some());
    store.clear("all").unwrap();
    assert_eq!(store.snapshot(i64::MAX).unwrap(), None);
    assert!(store.events(0, 10, "", "", 10).unwrap().is_empty());
}

#[test]
fn peaks_and_tick_weighted_means_survive_both_thinning_passes() {
    let dir = Temp::new();
    let mut db = dir.writer();
    let cfg = Settings {
        retention_days: 8,
        ..Settings::default()
    };
    for (at, cpu, net) in [
        (0, Some(5.), Some(200)),
        (2, Some(95.), Some(10)), // no full snapshot
        (4, None, None),
        (6, Some(f64::NAN), Some(1000)),
        (10, Some(20.), Some(150)),
        (12, Some(0.), Some(40)),
        (62, Some(55.), Some(100)),
    ] {
        let mut s = snapshot(at);
        s.hardware.cpu = cpu;
        s.interfaces.push(crate::model::Interface {
            name: "test0".into(),
            rx_bps: net.map(|n| n / 2),
            tx_bps: net.map(|n| n / 2),
            ..Default::default()
        });
        db.save(&s, &[], &cfg).unwrap();
        db.save(&s, &[], &cfg).unwrap(); // duplicate tick
    }
    let recent = db.graph_buckets(0, 100).unwrap();
    assert_eq!(recent.len(), 3);
    let first = &recent[0];
    assert_eq!(
        (
            first.cpu.count,
            first.cpu.min,
            first.cpu.mean,
            first.cpu.max
        ),
        (2, 5., 50., 95.)
    );
    assert_eq!(
        (first.net.count, first.net.min, first.net.max),
        (3, 10., 1000.)
    );
    assert_eq!(db.snapshot(6).unwrap().unwrap().at, 0);
    drop(db);
    let mut db = dir.writer();
    db.save(&snapshot(DAY + 100), &[], &cfg).unwrap();
    let minutes = db.graph_buckets(0, 100).unwrap();
    assert_eq!(minutes.len(), 2);
    assert_eq!((minutes[0].cpu.count, minutes[0].cpu.mean), (4, 30.));
    db.save(&snapshot(7 * DAY + 100), &[], &cfg).unwrap();
    let quarters = db.graph_buckets(0, 100).unwrap();
    assert_eq!(quarters.len(), 1);
    let b = &quarters[0];
    assert_eq!(
        (b.cpu.count, b.cpu.min, b.cpu.max, b.cpu.mean, b.cpu.peak_at),
        (5, 0., 95., 35., 2)
    );
    assert_eq!(
        (b.net.count, b.net.min, b.net.max, b.net.mean, b.net.peak_at),
        (6, 10., 1000., 250., 6)
    );
    db.save(&snapshot(8 * DAY + 1), &[], &cfg).unwrap();
    assert!(db.graph_buckets(0, 100).unwrap().is_empty());
    db.clear("snapshots").unwrap();
    assert_eq!(
        db.db.number("SELECT count(*) FROM graph_buckets").unwrap(),
        Some(0)
    );
}

#[test]
fn repeated_shutdown_tick_and_damaged_summary_do_not_change_snapshot_history() {
    let dir = Temp::new();
    let mut db = dir.writer();
    let cfg = Settings::default();
    let mut s = snapshot(59);
    s.hardware.cpu = Some(11.);
    db.save(&s, &[], &cfg).unwrap();
    s.at = 61;
    db.save(&s, &[], &cfg).unwrap();
    db.save(&s, &[Event::new(61, "monitoring", "stopped", "test")], &cfg)
        .unwrap();
    let graphs = db.graph_buckets(0, 61).unwrap();
    assert_eq!(graphs.len(), 1);
    assert_eq!(graphs[0].cpu.count, 2);
    let mut broken = graphs[0].clone();
    broken.cpu.peak_at = i64::MIN;
    db.db
        .exec("UPDATE graph_buckets SET data=?", &[Blob(&broken.encode())])
        .unwrap();
    assert!(db.graph_buckets(0, 61).unwrap().is_empty());
    assert_eq!(db.snapshot(61).unwrap(), Some(s));
}

#[test]
fn old_history_needs_no_migration_for_readers_and_keeps_exact_snapshots() {
    let dir = Temp::new();
    let mut db = dir.writer();
    let mut old = snapshot(44);
    old.hardware.cpu = Some(33.);
    db.save(&old, &[], &Settings::default()).unwrap();
    db.db.exec("DROP TRIGGER forget_graph", &[]).unwrap();
    db.db.exec("DROP TABLE graph_buckets", &[]).unwrap();
    drop(db);
    let reader = Store::open(&dir.path(), false).unwrap();
    assert!(reader.graph_buckets(0, 50).unwrap().is_empty());
    assert_eq!(reader.loads(0, 50).unwrap(), vec![(44, 33.)]);
    let mut db = dir.writer();
    db.save(&snapshot(100), &[], &Settings::default()).unwrap();
    assert_eq!(reader.snapshot(44).unwrap(), Some(old));
    assert_eq!(reader.graph_buckets(0, 100).unwrap().len(), 1);
    db.db.transaction(|| db.prune(0)).unwrap();
    assert!(reader.graph_buckets(0, 100).unwrap().is_empty());
}

#[test]
fn timestamp_seeks_are_inclusive_and_skip_payloads() {
    let dir = Temp::new();
    let mut writer = dir.writer();
    let reader = Store::open(&dir.path(), false).unwrap();
    assert_eq!(reader.sample_time(0, i64::MAX, false).unwrap(), None);
    for at in [10, 85, 300, 350] {
        writer
            .save(&snapshot(at), &[], &Settings::default())
            .unwrap();
    }
    writer
        .db
        .exec("UPDATE snapshots SET data=x'ff'", &[])
        .unwrap();
    assert_eq!(reader.sample_time(11, 349, false).unwrap(), Some(85));
    assert_eq!(reader.sample_time(11, 349, true).unwrap(), Some(300));
    assert_eq!(reader.sample_time(85, 85, false).unwrap(), Some(85));
    assert_eq!(reader.sample_time(86, 299, true).unwrap(), None);
    assert_eq!(reader.sample_time(350, 10, false).unwrap(), None);
}

#[test]
fn prune_oldest_to_budget() {
    let dir = Temp::new();
    let mut store = dir.writer();
    let events: Vec<_> = (0..400)
        .map(|at| Event::new(at, "network", "opened", "x".repeat(2048)))
        .collect();
    store
        .save(&snapshot(400), &events, &Settings::default())
        .unwrap();
    let bytes = 512 * 1024;
    store.db.transaction(|| store.prune(bytes)).unwrap();
    store
        .db
        .exec("PRAGMA wal_checkpoint(TRUNCATE)", &[])
        .unwrap();
    assert!(fs::metadata(dir.path()).unwrap().len() <= bytes);
    assert!(
        store.db.number("PRAGMA page_count").unwrap().unwrap() as u64 * store.page_size <= bytes
    );
    let retained = store.events(0, 400, "", "", 500).unwrap();
    assert!(retained.len() < events.len());
    assert_eq!(retained.first(), events.last());
    assert_eq!(store.snapshot(400).unwrap(), Some(snapshot(400)));
}

#[test]
fn rollback_and_corruption_errors() {
    let dir = Temp::new();
    let mut store = dir.writer();
    store
        .db
        .exec(
            "CREATE TRIGGER reject BEFORE INSERT ON events BEGIN SELECT RAISE(ABORT,'reject'); END",
            &[],
        )
        .unwrap();
    let event = Event::new(1, "process", "test", "test");
    assert!(
        store
            .save(&snapshot(1), &[event], &Settings::default())
            .is_err()
    );
    assert_eq!(store.snapshot(1).unwrap(), None);
    assert!(store.graph_buckets(0, 10).unwrap().is_empty());
    store.save(&snapshot(1), &[], &Settings::default()).unwrap();
    store
        .db
        .exec("UPDATE snapshots SET data=x'ffffffff'", &[])
        .unwrap();
    assert!(store.snapshot(1).is_err());
}

#[test]
fn destination_history_merges_old_snapshots_and_counter_intervals_once() {
    let dir = Temp::new();
    let mut db = dir.writer();
    let cfg = Settings::default();
    let mut c = crate::model::Connection {
        protocol: "TCP".into(),
        app: "Editor".into(),
        remote: "10.0.1.2:443".into(),
        state: "ESTABLISHED".into(),
        since: 10,
        tx_bps: Some(1000),
        ..Default::default()
    };
    let mut s = snapshot(10);
    s.connections.push(c.clone());
    db.save(&s, &[], &cfg).unwrap();
    db.db.exec("DROP TABLE destination_samples", &[]).unwrap();
    let reader = Store::open(&dir.path(), false).unwrap();
    let old = reader.destinations(0, 10, "", 1).unwrap();
    assert_eq!((old[0].first_sightings, old[0].tx_bytes), (1, None));
    let mut db = dir.writer();
    s.at = 20;
    let mut a = DestinationTick::new(20, 18, 2);
    a.observe(&c, Some([5, 90]), Some([5, 10]));
    a.observe(&c, Some([10, 30]), Some([5, 40])); // tx reset
    db.save_with_destinations(&s, &[], &cfg, &a).unwrap();
    s.at = 22; // No full snapshot at this tick.
    let mut b = DestinationTick::new(22, 20, 2);
    b.observe(&c, Some([2, 100]), Some([5, 90])); // rx reset
    c.app = "Other".into();
    b.observe(&c, Some([0, 200]), Some([0, 10]));
    c.state = "LISTEN".into();
    b.observe(&c, None, None);
    assert_eq!(b.peers.len(), 2);
    for _ in 0..2 {
        db.save_with_destinations(&s, &[], &cfg, &b).unwrap();
    }
    let rows = reader.destinations(0, 22, "private", 2).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!((rows[0].app.as_str(), rows[0].rx_bytes), ("Other", Some(0)));
    let row = &rows[1];
    assert_eq!(
        (row.first_seen, row.last_seen, row.samples, row.observations),
        (10, 22, 3, 4)
    );
    assert_eq!((row.rx_bytes, row.tx_bytes), (Some(5), Some(90)));
    assert_eq!((row.rx_observations, row.tx_observations), (2, 2));
    let clipped = reader.destinations(20, 22, "EDIT", 1).unwrap();
    assert_eq!((clipped[0].rx_bytes, clipped[0].tx_bytes), (None, Some(10)));
    let mut gap = DestinationTick::new(100, 22, 2);
    gap.observe(&s.connections[0], Some([99, 99]), Some([1, 1]));
    assert_eq!(gap.peers[0].tx_bytes, None);
    db.clear("network").unwrap();
    let retained = reader.destinations(0, 22, "", 1).unwrap();
    assert_eq!((retained[0].samples, retained[0].tx_bytes), (2, None));
    db.clear("snapshots").unwrap();
    assert!(reader.destinations(0, 22, "", 1).unwrap().is_empty());
}

#[test]
fn destination_samples_roll_back_and_follow_retention_and_budget() {
    let dir = Temp::new();
    let mut db = dir.writer();
    let cfg = Settings {
        retention_days: 1,
        ..Default::default()
    };
    let mut tick = DestinationTick::new(10, 8, 2);
    tick.observe(
        &crate::model::Connection {
            remote: "[::1]:80".into(),
            ..Default::default()
        },
        None,
        None,
    );
    db.db
        .exec(
            "CREATE TRIGGER reject BEFORE INSERT ON events BEGIN SELECT RAISE(ABORT,'reject'); END",
            &[],
        )
        .unwrap();
    assert!(
        db.save_with_destinations(&snapshot(10), &[Event::default()], &cfg, &tick)
            .is_err()
    );
    assert!(db.destinations(0, 10, "", 1).unwrap().is_empty());
    db.save_with_destinations(&snapshot(10), &[], &cfg, &tick)
        .unwrap();
    tick.at = DAY + 11;
    db.save_with_destinations(&snapshot(tick.at), &[], &cfg, &tick)
        .unwrap();
    assert_eq!(db.destinations(0, tick.at, "", 1).unwrap()[0].samples, 1);
    db.db.exec("DELETE FROM snapshots", &[]).unwrap();
    db.db.transaction(|| db.prune(0)).unwrap();
    assert!(db.destinations(0, tick.at, "", 1).unwrap().is_empty());
}

#[test]
fn reject_symlinks_and_public_files() {
    let dir = Temp::new();
    let path = dir.path();
    drop(dir.writer());
    let link = dir.0.join("link");
    symlink(&path, &link).unwrap();
    assert!(Store::open(&link, true).is_err());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(Store::open(&path, true).is_err());
}
