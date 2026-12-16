use super::*;

fn sample(at: i64) -> Update {
    let mut s = Snapshot {
        at,
        hardware: Hardware {
            cpu: Some(42.5),
            ram_used: 9 << 30,
            ram_total: 24 << 30,
            gpu: Some(32.4),
            uptime: 76000,
            ..Default::default()
        },
        ..Default::default()
    };
    s.processes = vec![
        Process {
            pid: 200,
            start: 10,
            name: "Studio".into(),
            cpu: Some(68.2),
            ram: 3 << 30,
            tx_bps: Some(1024),
            ..Default::default()
        },
        Process {
            pid: 202,
            ppid: 200,
            name: "Studio".into(),
            ..Default::default()
        },
    ];
    s.access.push(Access {
        resource: "Microphone".into(),
        app: "Studio".into(),
        pid: Some(200),
        status: "streaming".into(),
        source: "PipeWire".into(),
        since: at - 15,
        permission: "unknown".into(),
        ..Default::default()
    });
    s.source("Screen", "partial", "Limited visibility");
    s.source("Camera", "unavailable", "No source");
    let mut e = Event::new(
        at - 5,
        "privacy",
        "stopped",
        "Studio · Screen stream stopped",
    );
    e.resource = "Screen".into();
    e.app = "Studio".into();
    Update {
        snapshot: s,
        events: vec![e],
        persistent: false,
        cfg: Settings::default(),
    }
}

#[test]
fn overview() {
    let a = App::new(sample(1_800_000_000));
    let plain = a.render(112, 30).plain();
    println!("{plain}");
    assert!(plain.contains("streaming · Studio"));
    assert!(plain.contains("5s ago · Studio"));
    assert!(plain.contains("unavailable"));
    assert!(!plain.contains("Idle"));
    assert!(plain.contains("SESSION ONLY"));
}

#[test]
fn navigate_all_views_and_resize() {
    let mut a = App::new(sample(now()));
    for i in 0..PAGES.len() {
        a.handle(Key::Char((b'1' + i as u8) as char)).unwrap();
        for tab in 0..tabs(i).len() {
            assert_eq!((a.page, a.tab), (i, tab));
            for (w, h) in [
                (0, 0),
                (51, 10),
                (52, 13),
                (64, 19),
                (78, 20),
                (80, 24),
                (112, 32),
            ] {
                a.render(w, h);
            }
            if i != 8 {
                a.inspect().unwrap();
                a.render(64, 19);
                a.handle(Key::Esc).unwrap();
            }
            a.handle(Key::Tab).unwrap();
        }
    }
}

#[test]
fn time_travel_is_read_only_and_back_live_recovers() {
    let at = now();
    let mut a = App::new(sample(at - 30));
    a.accept(sample(at - 20));
    a.accept(sample(at - 10));
    a.jump(at - 25).unwrap();
    assert_eq!(a.update.snapshot.at, at - 30);
    a.accept(sample(at));
    a.handle(Key::Right).unwrap();
    assert_eq!(a.update.snapshot.at, at - 20);
    assert!(a.handle(Key::Char('!')).is_err());
    a.handle(Key::Char('L')).unwrap();
    assert_eq!(a.update.snapshot.at, at);
    a.handle(Key::Char('!')).unwrap();
    a.input = "pause".into();
    a.submit().unwrap();
    a.input = "wrong".into();
    assert!(a.submit().is_err());
    assert_eq!(parse_time("5m", at).unwrap(), at - 300);
    assert!(parse_time("-1s", at).is_err());
    assert_eq!(timestamp(1_709_164_800), "2024-02-29 00:00:00 UTC");
}

#[test]
fn stream_time_excludes_handles_and_counts_overlapping_intervals_once() {
    let at = 1_800_000_000;
    let mut update = sample(at);
    for (status, offset) in [("open", 120), ("streaming", 30)] {
        let mut e = Event::new(at - 5, "privacy", "stopped", "Microphone");
        e.resource = "Microphone".into();
        e.access_status = status.into();
        e.observed_since = Some(at - offset);
        update.events.push(e);
    }
    let mut a = App::new(update);
    a.change(2, 0);
    assert!(
        a.current()
            .unwrap()
            .details
            .iter()
            .any(|s| s.contains("2 observed streams · ~30s"))
    );
    a.ask(Prompt::Clear("all".into()));
    a.input = "no".into();
    assert!(a.submit().is_err());
    assert!(!a.exit_after_clear);
}

#[test]
fn app_groups_have_no_process_controls() {
    let mut app = App::new(sample(now()));
    app.change(1, 1);
    let table = app.table();
    assert_eq!(table.rows.len(), 1);
    assert_eq!(table.rows[0].cells[1], "2");
    assert!(app.handle(Key::Char('!')).is_err());
    app.query = "missing".into();
    assert!(app.table().rows.is_empty());
}
