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
    let mut a = App::new(sample(1_800_000_000));
    let plain = a.render(112, 30).plain();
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
    a.inspect().unwrap();
    assert!(
        a.render(112, 32)
            .plain()
            .contains("2 observed streams · ~30s")
    );
    a.handle(Key::Esc).unwrap();
    a.ask(Prompt::Clear("all".into()));
    a.input = "no".into();
    assert!(a.submit().is_err());
    assert!(!a.exit_after_clear);
}

#[test]
fn reported_name_explained_in_both_live_and_saved_views() {
    let mut u = sample(1800000000);
    u.snapshot.access[0].app = "Zen (reported)".into();
    u.snapshot.access[0].pid = None;
    u.snapshot.access[0].resource = "Screen".into();
    u.events[0].app = "Zen (reported)".into();
    let mut a = App::new(u);
    for tab in [0, 1] {
        a.change(2, tab);
        a.query = "Zen".into();
        a.inspect().unwrap();
        let view = a.render(110, 34).plain();
        assert!(view.contains("PipeWire supplied the app name"));
        assert!(view.contains("saved or sent"));
    }
}

#[test]
fn connection_tracks_the_socket_not_row_position() {
    let at = 1_800_000_000;
    let mut u = sample(at);
    let mut socket = Connection {
        protocol: "TCP".into(),
        local: "192.0.2.15:4192".into(),
        remote: "203.0.113.42:443".into(),
        state: "ESTABLISHED".into(),
        app: "rex".into(),
        pid: Some(202),
        rx_bps: Some(0),
        tx_bps: Some(0),
        since: at - 127,
    };
    u.snapshot.connections.push(socket.clone());
    let mut a = App::new(u);
    a.change(3, 0);
    a.inspect().unwrap();
    let first = a.render(112, 27).plain();
    for text in [
        "NETWORK / CONNECTION",
        "rex  ·  PID 202",
        "LOCAL",
        "REMOTE",
        "↓ Download",
        "↑ Upload",
        "None observed",
        "2m 07s",
    ] {
        assert!(first.contains(text), "{text}");
    }
    let mut next = sample(at + 2);
    socket.tx_bps = Some(8192);
    next.snapshot.connections = vec![
        Connection {
            remote: "198.51.100.1:443".into(),
            ..socket.clone()
        },
        socket.clone(),
    ];
    a.accept(next);
    assert!(a.render(86, 25).plain().contains("8.0K/s"));
    a.render(52, 13);
    a.handle(Key::End).unwrap();
    assert!(a.render(52, 13).plain().contains("Device access"));
    let mut reused = sample(at + 4);
    reused.snapshot.processes[1].start = at + 3;
    reused.snapshot.connections.push(socket);
    a.accept(reused);
    assert!(a.render(90, 28).plain().contains("No longer observed"));
}

#[test]
fn input_handles_group_only_for_the_same_process_and_keep_each_path() {
    let mut update = sample(1_800_000_000);
    for (i, pid) in [Some(202), Some(202), Some(211), None, None]
        .into_iter()
        .enumerate()
    {
        update.snapshot.access.push(Access {
            resource: "Input".into(),
            status: "open".into(),
            app: "Hyprland".into(),
            device: format!("/dev/input/event{i}"),
            pid,
            source: "/proc/*/fd".into(),
            since: update.snapshot.at - 30 - i as i64,
            ..Default::default()
        });
    }
    for i in 0..2 {
        update.events.push(Event {
            resource: "Input".into(),
            app: "Hyprland".into(),
            pid: Some(202),
            detail: format!("event {i}"),
            ..Event::new(
                update.snapshot.at,
                "privacy",
                "observed",
                "Hyprland · Input device handle observed",
            )
        });
    }
    let mut a = App::new(update);
    let overview = a.render(124, 36).plain();
    assert!(overview.contains("open · Hyprland ×2 +3"));
    assert!(overview.contains("Input ×2 · observed"));
    assert_eq!(access_for(&a.update.snapshot, 202), "Input ×2");
    a.change(2, 0);
    assert_eq!(
        a.table()
            .rows
            .iter()
            .filter(|r| r.cells[0].starts_with("Input"))
            .count(),
        4
    );
    a.query = "/dev/input/event1".into();
    assert_eq!(a.table().rows.len(), 1);
    assert_eq!(a.current().unwrap().cells[5], "varies");
    a.inspect().unwrap();
    let dialog = a.render(110, 34).plain();
    assert!(dialog.contains("/dev/input/event0") && dialog.contains("/dev/input/event1"));
    assert!(!dialog.contains("/dev/input/event2"));
    assert!(dialog.contains("does not show whether"));
    a.change(2, 1);
    assert_eq!(a.table().rows.len(), 3);
}

#[test]
fn process_shortcuts_and_clicks_sort_reverse_and_scope_text_filters() {
    use Key::*;
    let mut a = App::new(sample(1_800_000_000));
    a.change(1, 0);
    a.update.snapshot.processes[1].user = "200".into();
    let view = a.render(124, 36).plain();
    let header = view.lines().nth(6).unwrap();
    let x = crate::terminal::width(header.split_once("PID").unwrap().0);
    a.handle(Click(x, 7)).unwrap();
    assert_eq!(a.sort, 2);
    a.handle(Click(x, 6)).unwrap();
    assert_eq!(a.table().sort, Some((1, false)));
    a.handle(Char('i')).unwrap();
    assert_eq!(a.current().unwrap().pid, Some(202));
    for key in [
        Char('f'),
        Click(x, 6),
        Char('2'),
        Char('0'),
        Char('0'),
        Enter,
    ] {
        a.handle(key).unwrap();
    }
    assert_eq!(a.table().rows.len(), 1);
    assert_eq!(a.current().unwrap().pid, Some(200));
    assert!(a.render(124, 36).plain().contains("Filter PID: 200"));
    for key in [
        Esc,
        Char('f'),
        Char('r'),
        Char('2'),
        Char('0'),
        Char('0'),
        Enter,
    ] {
        a.handle(key).unwrap();
    }
    assert_eq!(a.current().unwrap().pid, Some(202));
    a.handle(Tab).unwrap();
    assert!(a.filter_column.is_none() && a.query.is_empty());
    a.change(1, 2);
    a.handle(Char('s')).unwrap();
    assert!(a.table().sort.is_none());
}

#[test]
fn timeline_is_modal_and_expired_frames_never_fall_back_to_other_samples() {
    use Key::*;
    let mut a = App::new(sample(123));
    a.accept(sample(234));
    a.handle(Char('t')).unwrap();
    a.handle(Left).unwrap();
    assert!(a.render(52, 13).plain().contains("TIMELINE"));
    a.handle(Char('!')).unwrap();
    assert!(a.prompt.is_none());
    a.frames.pop_front();
    assert!(a.handle(Enter).unwrap_err().contains("expired"));
    assert!(a.mode == Mode::Live && a.update.snapshot.at == 234);
    a.handle(Char('T')).unwrap();
    assert!(matches!(a.prompt, Some(Prompt::Time)));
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
