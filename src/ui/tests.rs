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
            ram: 1 << 20,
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

/// The screen once everything has slid into place.
fn settled(a: &mut App, w: usize, h: usize) -> String {
    for _ in 0..2 {
        a.view.tick += 2.;
        a.render(w, h);
    }
    a.render(w, h).plain()
}

/// A busy machine: long names, odd characters, many of everything, and things that end.
fn crowd(at: i64, round: usize) -> Update {
    let mut u = sample(at);
    let s = &mut u.snapshot;
    s.hardware.cores = (0..32).map(|i| i as f64 * 3.2).collect();
    s.hardware.sensors = (0..9)
        .flat_map(|i| (0..4).map(move |j| (i, j)))
        .map(|(i, j)| Metric {
            name: format!("chip{i} · Core {j}"),
            value: format!("{}.0 °C", 30 + i * 8 + j + round % 3),
        })
        .collect();
    for i in 0..120u32 {
        s.processes.push(Process {
            pid: 1000 + i,
            ppid: 1,
            start: 5,
            name: format!("応用プログラム-with-a-long-name-{i}"),
            exe: format!("/opt/app-{i}/bin/app-{i}"),
            cpu: Some(f64::from(i * 7 % 100) + round as f64),
            ram: u64::from(i + 1) << 26,
            gpu: Some(f64::from(i)),
            rx_bps: Some(u64::from(i) << 14),
            tx_bps: Some(u64::from(i) << 12),
            user: "someone-with-a-name".into(),
            ..Default::default()
        });
        if !(i as usize + round).is_multiple_of(3) {
            s.connections.push(Connection {
                protocol: "TCP".into(),
                local: format!("[2001:db8:ffff:ffff:ffff:ffff:ffff:1]:{}", 2000 + i),
                remote: format!("[2001:db8:aaaa:bbbb:cccc:dddd:eeee:{i}]:443"),
                state: if i % 2 == 0 { "ESTABLISHED" } else { "LISTEN" }.into(),
                app: format!("応用プログラム-with-a-long-name-{i}"),
                pid: Some(1000 + i),
                rx_bps: Some(u64::MAX >> 20),
                tx_bps: Some(0),
                since: at - 3,
            });
        }
    }
    for (i, name) in world::SENSES.iter().enumerate() {
        s.source(
            name,
            ["ok", "partial", "unavailable", "disabled"][i % 4],
            "Detail",
        );
        if (i + round).is_multiple_of(2) {
            s.access.push(Access {
                resource: name.to_string(),
                app: "応用プログラム-with-a-long-name-1".into(),
                pid: Some(1001),
                status: "open".into(),
                since: at - 5,
                ..Default::default()
            });
        }
    }
    for name in [
        "Hardware",
        "Processes",
        "GPU",
        "PipeWire",
        "/proc/*/fd",
        "Sockets",
        "Power",
    ] {
        s.source(
            name,
            "partial",
            "A long explanation of what can and cannot be seen here",
        );
    }
    for i in 0..40 {
        let level = ["info", "warning", "critical"][i % 3];
        u.events.push(Event {
            level: level.into(),
            ..Event::new(
                at - i as i64,
                "detection",
                "found",
                "Upload anomaly · 応用プログラム",
            )
        });
    }
    u
}

#[test]
fn every_page_fits_every_window_in_every_mode() {
    let at = 1_800_000_000;
    let empty = || Update {
        snapshot: Snapshot::default(),
        events: vec![],
        persistent: true,
        cfg: Settings::default(),
    };
    for full in [false, true] {
        let mut a = App::new(if full { crowd(at, 0) } else { empty() }, 0.);
        for i in 1..5 {
            let mut next = if full {
                crowd(at + i, i as usize)
            } else {
                empty()
            };
            next.snapshot.at = at + i;
            (a.view.tick, a.view.live.now) = (i as f64, i as f64);
            a.accept(next);
        }
        for mode in 0..3 {
            match mode {
                1 => drop(a.handle(Key::Char(' ')).unwrap()),
                2 => a.jump(at + 3).unwrap(),
                _ => (),
            }
            for (page, name) in PAGES.iter().enumerate() {
                for tab in 0..tabs(page).len() {
                    a.change(page, tab);
                    for (w, h) in [
                        (0, 0),
                        (1, 1),
                        (23, 5),
                        (24, 6),
                        (28, 5),
                        (52, 13),
                        (79, 60),
                        (200, 23),
                        (80, 24),
                        (81, 33),
                        (99, 27),
                        (109, 41),
                        (110, 24),
                        (150, 42),
                        (237, 70),
                    ] {
                        a.width = w;
                        let view = a.render(w, h).plain();
                        if w >= 80 && h >= 24 {
                            assert!(view.contains(name), "{name} {w}x{h}");
                        }
                        for key in [
                            Key::Ctrl('d'),
                            Key::Char('l'),
                            Key::Char('j'),
                            Key::Char('i'),
                            Key::Char('J'),
                            Key::Char('j'),
                            Key::Char('?'),
                            Key::Char('?'),
                            Key::Enter,
                        ] {
                            let _ = a.handle(key);
                            a.view.tick += 1.;
                            a.render(w, h); // starts every slide
                            a.view.tick += 1.;
                            a.render(w, h);
                            a.prompt = None;
                        }
                        a.dialog = None;
                        a.change(page, tab);
                    }
                }
            }
        }
    }
}

#[test]
fn overview() {
    let mut a = App::new(sample(1_800_000_000), 0.);
    let plain = a.render(112, 30).plain();
    assert!(plain.contains("Studio · microphone"));
    assert!(plain.contains("Studio (2)"));
    assert!(plain.contains("can't see")); // the camera, which has no source
    assert!(a.render(112, 40).plain().contains("Studio Screen stream"));
    for text in ["recording", "live"] {
        assert!(!plain.contains(text)); // the microphone is the news
    }
    let small = a.render(60, 40).plain();
    assert!(small.contains("60 / 80") && small.contains("40 ✓"));
}

#[test]
fn keys_reach_every_page_and_section() {
    let mut a = App::new(sample(now()), 0.);
    for (i, page) in PAGES.iter().enumerate() {
        let key = match i {
            HISTORY => 'a',
            SETTINGS => ',',
            _ => (b'1' + i as u8) as char,
        };
        a.handle(Key::Char(key)).unwrap();
        assert!(a.render(150, 40).plain().contains(page));
        for tab in 0..tabs(i).len() {
            assert_eq!((a.page, a.tab), (i, tab));
            if !a.live() && i != SETTINGS && !a.table().rows.is_empty() {
                a.handle(Key::Enter).unwrap();
                assert!(a.dialog.is_some());
                a.render(80, 24);
                a.handle(Key::Esc).unwrap();
                assert!(a.dialog.is_none());
            }
            a.handle(Key::Char('s')).unwrap();
        }
        assert_eq!((a.page, a.tab), (i, 0));
    }
    // Esc leaves history and the settings for the page they were opened from.
    a.handle(Key::Esc).unwrap();
    assert_eq!(a.page, GRAPHS);
    for (key, page) in [
        ('L', 0),
        ('H', GRAPHS),
        ('a', HISTORY),
        (',', SETTINGS),
        (',', GRAPHS),
        ('g', GRAPHS),
        ('t', 0),
        ('c', SETTINGS),
    ] {
        a.handle(Key::Char(key)).unwrap();
        assert_eq!(a.page, page, "{key}");
    }
    assert_eq!(a.tab, 2);
}

#[test]
fn history_and_settings_have_no_tab_while_they_are_closed() {
    let mut a = App::new(sample(now()), 0.);
    let tabs = |a: &mut App| {
        a.render(150, 40)
            .plain()
            .lines()
            .next()
            .unwrap()
            .to_string()
    };
    assert!(!tabs(&mut a).contains("History") && !tabs(&mut a).contains("Settings"));
    a.handle(Key::Char('a')).unwrap();
    assert!(tabs(&mut a).contains("a History"));
}

#[test]
fn overview_shows_apps_and_connections_and_the_cursor_moves_between_them() {
    let mut u = sample(now());
    for i in 0..3 {
        u.snapshot.connections.push(Connection {
            app: "Studio".into(),
            pid: Some(202),
            protocol: "TCP".into(),
            local: format!("192.0.2.1:4000{i}"),
            remote: format!("203.0.113.{i}:443"),
            state: "ESTABLISHED".into(),
            ..Default::default()
        });
    }
    let mut a = App::new(u, 0.);
    for (w, h) in [(150, 42), (80, 24)] {
        let text = settled(&mut a, w, h);
        for part in ["Apps", "Connections", "Studio", "203.0.113.2:443"] {
            assert!(text.contains(part), "{part}\n{text}");
        }
    }
    assert!(a.handle(Key::Char('!')).is_err()); // two processes, so which one?
    a.handle(Key::Char('l')).unwrap();
    assert!(settled(&mut a, 150, 42).contains("peak")); // the app, where connections were
    a.handle(Key::Char('s')).unwrap();
    a.handle(Key::Char('j')).unwrap();
    assert_eq!((a.page, a.tab), (OVERVIEW, 1));
    assert!(a.view.pick[NETWORK].ends_with("203.0.113.1:443"));
    assert_eq!(a.view.pick[OVERVIEW], "Studio");
    a.handle(Key::Char('l')).unwrap();
    assert!(settled(&mut a, 150, 42).contains("Used for"));
    a.handle(Key::Char('i')).unwrap();
    a.handle(Key::Char('j')).unwrap(); // the panel follows the cursor
    assert!(settled(&mut a, 150, 42).contains("192.0.2.1:40002"));
    a.handle(Key::Esc).unwrap();
    // A click puts the cursor into the table it lands on.
    let text = settled(&mut a, 150, 42);
    let y = text
        .lines()
        .position(|l| l.starts_with("  Studio"))
        .unwrap();
    a.handle(Key::Click(4, y)).unwrap();
    assert_eq!((a.tab, a.view.pick[OVERVIEW].as_str()), (0, "Studio"));
}

#[test]
fn the_sidebar_of_processes_is_about_the_one_under_the_cursor() {
    let mut a = App::new(sample(now()), 0.);
    a.change(PROCESSES, 0);
    let pids: Vec<_> = a.table().rows.iter().filter_map(|r| r.pid).collect();
    for pid in pids {
        let text = settled(&mut a, 150, 42);
        let head = text.lines().nth(2).unwrap();
        assert!(head.ends_with(&pid.to_string()), "{head}");
        assert!(text.contains("Started by") && text.contains("Threads"));
        a.handle(Key::Char('j')).unwrap();
    }
}

#[test]
fn findings_filter_by_category_not_title() {
    let mut u = sample(1_800_000_000);
    u.events = vec![
        Event::new(10, "detection", "anomaly", "monitoring"),
        Event::new(11, "monitoring", "gap", "Paused"),
    ];
    let mut a = App::new(u, 0.);
    a.change(HISTORY, 1);
    assert!(a.render(120, 40).plain().contains("performance"));
    for key in "fmonitoring".chars() {
        a.handle(Key::Char(key)).unwrap();
    }
    a.handle(Key::Enter).unwrap();
    let t = a.table();
    assert_eq!(t.rows.len(), 1);
    assert_eq!(t.rows[0].cells[1], "monitoring");
    a.handle(Key::Esc).unwrap();
    assert_eq!(a.table().rows.len(), 2);
}

#[test]
fn activity_counts_repeats_and_forgets_dismissed_findings() {
    let mut u = sample(1_800_000_000);
    for i in 0..3 {
        u.events.push(Event {
            level: "warning".into(),
            ..Event::new(
                1_799_999_990 + i,
                "detection",
                "found",
                "Upload anomaly · wlan0",
            )
        });
    }
    let mut a = App::new(u, 0.);
    assert!(a.render(120, 40).plain().contains("×3"));
    a.change(HISTORY, 1);
    a.render(120, 40);
    assert_eq!(a.table().rows.len(), 1);
    a.handle(Key::Char('d')).unwrap();
    a.render(120, 40);
    assert!(a.table().rows.is_empty());
    a.change(0, 0);
    assert!(!a.render(120, 40).plain().contains("wlan0"));
}

#[test]
fn time_travel_is_read_only_and_back_live_recovers() {
    let at = now();
    let mut a = App::new(sample(at - 30), 0.);
    a.accept(sample(at - 20));
    a.accept(sample(at - 10));
    a.jump(at - 25).unwrap();
    assert_eq!(a.update.snapshot.at, at - 30);
    a.accept(sample(at));
    a.handle(Key::Right).unwrap();
    assert_eq!(a.update.snapshot.at, at - 20);
    assert!(a.handle(Key::Char('!')).is_err());
    a.change(PROCESSES, 0);
    a.handle(Key::Char(' ')).unwrap();
    assert_eq!(a.update.snapshot.at, at);
    a.handle(Key::Char('!')).unwrap();
    a.handle(Key::Char('K')).unwrap(); // the lit letter, then a question
    assert!(a.render(120, 40).plain().contains("yes"));
    a.handle(Key::Enter).unwrap(); // not an answer
    assert!(matches!(a.prompt, Some(Prompt::Confirm(_, "kill"))));
    a.handle(Key::Char('n')).unwrap();
    assert!(a.prompt.is_none());
    a.handle(Key::Char('!')).unwrap();
    for (w, h) in [(80, 24), (150, 42)] {
        let text = a.render(w, h).plain();
        assert!(text.contains("Pause") && text.contains("Faster"), "{text}");
    }
    for _ in 0..4 {
        a.handle(Key::Char('l')).unwrap();
    }
    assert!(matches!(a.prompt, Some(Prompt::Action(_, 4))));
    assert!(a.handle(Key::Char('P')).is_err()); // a made-up process is not touched
    assert!(a.prompt.is_none());
    assert_eq!(parse_time("5m", at).unwrap(), at - 300);
    assert!(parse_time("-1s", at).is_err());
    assert_eq!(timestamp(1_709_164_800), "2024-02-29 00:00:00");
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
    let mut a = App::new(update, 0.);
    a.change(PRIVACY, 0);
    a.inspect().unwrap();
    assert!(settled(&mut a, 112, 32).contains("2 observed streams · ~30s"));
    a.handle(Key::Esc).unwrap();
    a.ask(Prompt::Clear("all".into()));
    a.input = "no".into();
    assert!(a.submit().is_err());
    assert!(!a.exit_after_clear);
}

#[test]
fn reported_names_are_marked_in_both_live_and_saved_views() {
    let mut u = sample(1800000000);
    u.snapshot.access[0].app = "Zen (reported)".into();
    u.snapshot.access[0].pid = None;
    u.snapshot.access[0].resource = "Screen".into();
    u.events[0].app = "Zen (reported)".into();
    let mut a = App::new(u, 0.);
    a.view.pick[PRIVACY] = "Screen".into();
    for (page, tab) in [(PRIVACY, 0), (HISTORY, 2)] {
        a.change(page, tab);
        a.query = "Zen".into();
        a.inspect().unwrap();
        let view = settled(&mut a, 110, 34);
        assert!(view.contains("Reported by the app · not verified"));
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
    let mut a = App::new(u, 0.);
    a.change(NETWORK, 0);
    a.inspect().unwrap();
    let first = settled(&mut a, 109, 27);
    for text in [
        "Network / Connection",
        "rex  ·  PID 202",
        "Local",
        "Remote",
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
    assert!(settled(&mut a, 86, 25).contains("8.0K/s"));
    a.render(80, 24);
    for _ in 0..9 {
        a.handle(Key::Char('J')).unwrap();
    }
    assert!(settled(&mut a, 80, 24).contains("Device access"));
    let mut reused = sample(at + 4);
    reused.snapshot.processes[1].start = at + 3;
    reused.snapshot.connections.push(socket);
    a.accept(reused);
    assert!(settled(&mut a, 90, 28).contains("No longer observed"));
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
    let mut a = App::new(update, 0.);
    let view = a.render(124, 36).plain();
    assert!(view.contains("Hyprland Input device") && view.contains("×2"));
    assert_eq!(access_for(&a.update.snapshot, 202), "Input ×2");
    a.change(PRIVACY, 0);
    a.view.pick[PRIVACY] = "Input".into();
    assert_eq!(access_groups(&a.update.snapshot, "Input").len(), 4);
    a.inspect().unwrap();
    let dialog = settled(&mut a, 160, 60);
    for i in 0..5 {
        assert!(dialog.contains(&format!("/dev/input/event{i}")));
    }
    a.change(HISTORY, 2);
    assert_eq!(a.table().rows.len(), 3);
}

#[test]
fn process_shortcuts_and_clicks_sort_reverse_and_scope_text_filters() {
    use Key::*;
    let mut a = App::new(sample(1_800_000_000), 0.);
    a.change(PROCESSES, 0);
    a.width = 124;
    a.update.snapshot.processes[1].user = "200".into();
    let view = a.render(124, 36).plain();
    let header = view.lines().nth(3).unwrap();
    let x = crate::terminal::width(header.split_once("PID").unwrap().0);
    a.handle(Click(x, 4)).unwrap();
    assert_eq!(a.sort, 2);
    a.handle(Click(x, 3)).unwrap();
    assert_eq!(a.table().sort, Some((1, false)));
    a.handle(Char('I')).unwrap();
    assert_eq!(a.current().unwrap().pid, Some(202));
    for key in [
        Char('f'),
        Click(x, 3),
        Char('2'),
        Char('0'),
        Char('0'),
        Enter,
    ] {
        a.handle(key).unwrap();
    }
    assert_eq!(a.table().rows.len(), 1);
    assert_eq!(a.current().unwrap().pid, Some(200));
    assert!(a.render(124, 36).plain().contains("200"));
    for key in [
        Esc,
        Char('f'),
        Char('e'),
        Char('2'),
        Char('0'),
        Char('0'),
        Enter,
    ] {
        a.handle(key).unwrap();
    }
    assert_eq!(a.current().unwrap().pid, Some(202));
    a.handle(Char('s')).unwrap();
    assert!(a.filter_column.is_none() && a.query.is_empty());
    a.change(PROCESSES, 1);
    assert_eq!(a.table().sort, Some((1, false))); // the tree starts in its natural order
}

#[test]
fn the_cursor_follows_its_row_through_new_samples() {
    let load = |at, loads: [f64; 3]| {
        let mut u = sample(at);
        u.snapshot.processes = loads
            .into_iter()
            .zip(300..)
            .map(|(cpu, pid)| Process {
                pid,
                cpu: Some(cpu),
                ..Default::default()
            })
            .collect();
        u
    };
    let mut a = App::new(load(100, [30., 20., 10.]), 0.);
    a.change(PROCESSES, 0);
    a.render(100, 30);
    a.handle(Key::Char('j')).unwrap();
    assert_eq!(a.current().unwrap().pid, Some(301));
    a.accept(load(101, [30., 5., 10.]));
    assert_eq!((a.index, a.current().unwrap().pid), (2, Some(301)));
    a.render(100, 30);
    a.handle(Key::Char('G')).unwrap();
    a.handle(Key::Char('k')).unwrap();
    a.handle(Key::Char('k')).unwrap();
    a.accept(load(102, [1., 5., 10.]));
    assert_eq!((a.index, a.current().unwrap().pid), (0, Some(302)));

    a.change(HISTORY, 0);
    a.render(100, 30);
    let mut next = sample(103);
    a.update
        .events
        .push(Event::new(50, "system", "found", "Old"));
    a.ready = None;
    a.render(100, 30);
    a.handle(Key::Char('j')).unwrap();
    next.events = vec![Event::new(103, "system", "found", "New")];
    next.events.extend(a.update.events.iter().cloned());
    a.accept(next);
    assert_eq!(a.current().unwrap().cells[3], "Old");
}

#[test]
fn open_inspectors_follow_their_process_and_device() {
    let mut a = App::new(sample(100), 0.);
    a.handle(Key::Char('i')).unwrap();
    assert!(settled(&mut a, 110, 34).contains("68.2%"));
    let mut next = sample(102);
    next.snapshot.processes[0].cpu = Some(12.3);
    a.accept(next);
    let view = settled(&mut a, 110, 34);
    assert!(view.contains("12.3%") && !view.contains("68.2%"));
    let mut next = sample(104);
    next.snapshot.processes[0].start = 103; // the number went to another process
    a.accept(next);
    let view = settled(&mut a, 110, 34);
    assert!(view.contains("Exited") && view.contains("12.3%"));

    a.change(PRIVACY, 0);
    a.handle(Key::Char('i')).unwrap();
    assert!(settled(&mut a, 110, 34).contains("STREAMING"));
    let mut next = sample(106);
    next.snapshot.access.clear();
    a.accept(next);
    assert!(!settled(&mut a, 110, 34).contains("STREAMING"));
}

#[test]
fn vpn_traffic_is_not_counted_twice() {
    let mut s = Snapshot::default();
    for (name, rx) in [("lo", 7), ("wlan0", 100), ("tailscale0", 90), ("eth0", 1)] {
        s.interfaces.push(Interface {
            name: name.into(),
            rx_bps: Some(rx),
            ..Default::default()
        });
    }
    let card = |n: &str| matches!(n, "wlan0" | "eth0");
    assert_eq!(total_net(&s, false, card), Some(101));
    assert_eq!(total_net(&s, false, |_| false), Some(191)); // a container has no card
}

#[test]
fn the_listening_app_is_named_instead_of_the_sound_server() {
    let mut u = sample(1_800_000_000);
    let s = &mut u.snapshot;
    for (pid, name) in [(300, "zen"), (301, "pipewire")] {
        s.processes.push(Process {
            pid,
            name: name.into(),
            ram: 1 << 30,
            ..Default::default()
        });
    }
    s.access[0].pid = None;
    s.access[0].app = "Zen (reported)".into();
    s.access.push(Access {
        resource: "Microphone".into(),
        app: "pipewire".into(),
        pid: Some(301),
        status: "open".into(),
        ..Default::default()
    });
    let mut a = App::new(u, 0.);
    let view = settled(&mut a, 150, 40);
    assert!(view.contains("zen · microphone") && !view.contains("pipewire ·"));
    let zen = view.lines().find(|l| l.contains(" zen ")).unwrap();
    assert!(zen.contains("microphone"));
    a.change(PRIVACY, 0);
    a.handle(Key::Char('i')).unwrap();
    assert!(settled(&mut a, 150, 40).contains("Reported by the app · not verified"));
    // Without a known listener the sound server is all there is to show.
    let mut next = sample(1_800_000_002);
    next.snapshot.processes = a.update.snapshot.processes.clone();
    next.snapshot.access = a.update.snapshot.access[1..].to_vec();
    a.handle(Key::Esc).unwrap();
    a.accept(next);
    assert!(settled(&mut a, 150, 40).contains("pipewire · microphone"));
}

#[test]
fn the_sidebar_stays_on_every_section_of_a_page() {
    let mut a = App::new(sample(now()), 0.);
    for (page, titles) in [
        (OVERVIEW, ["Privacy", "System", "Traffic"]),
        (PROCESSES, ["CPU", "Started by", "Connections"]),
        (NETWORK, ["Traffic", "Sockets", "Listening Ports"]),
    ] {
        for tab in 0..tabs(page).len() {
            a.change(page, tab);
            let text = settled(&mut a, 150, 42);
            let side: String = text
                .lines()
                .map(|l| l.chars().skip(110).collect::<String>() + "\n")
                .collect();
            for title in titles {
                assert!(side.contains(title), "{page} {tab} {title}\n{text}");
            }
        }
    }
}

#[test]
fn the_tree_sorts_siblings_and_keeps_them_below_their_parent() {
    let mut u = sample(now());
    u.snapshot.processes = [
        (1, 0, 0.),
        (2, 1, 5.),
        (3, 1, 9.),
        (4, 2, 50.),
        (5, 6, 1.),
        (6, 5, 1.),
    ]
    .map(|(pid, ppid, cpu)| Process {
        pid,
        ppid,
        cpu: Some(cpu),
        ..Default::default()
    })
    .into();
    let mut a = App::new(u, 0.);
    a.change(PROCESSES, 1);
    let pids = |a: &App| {
        a.table()
            .rows
            .iter()
            .filter_map(|r| r.pid)
            .collect::<Vec<_>>()
    };
    assert_eq!(pids(&a), [1, 2, 4, 3, 5, 6]);
    a.handle(Key::Char('C')).unwrap();
    assert_eq!(pids(&a), [1, 3, 2, 4, 5, 6]);
}

#[test]
fn cores_are_switched_with_keys() {
    assert_eq!(allowed(Some("0-1, 3"), 4), [true, true, false, true]);
    assert_eq!(allowed(Some("?"), 2), [true, true]);
    let mut a = App::new(sample(now()), 0.);
    let p = a.update.snapshot.processes[0].clone();
    a.prompt = Some(Prompt::Cores(p, vec![true, false], 0));
    assert!(a.render(80, 24).plain().contains("core 0 on"));
    a.handle(Key::Char(' ')).unwrap();
    a.handle(Key::Enter).unwrap();
    assert!(a.message.contains("one core") && a.prompt.is_some());
    a.handle(Key::Char('h')).unwrap();
    a.handle(Key::Char(' ')).unwrap();
    assert!(a.render(150, 42).plain().contains("○● "));
}

#[test]
fn the_timeline_and_the_inspector_slide_away() {
    let mut a = App::new(sample(now()), 0.);
    for (open, word) in [('t', "Timeline"), ('i', "PID")] {
        a.handle(Key::Char(open)).unwrap();
        assert!(settled(&mut a, 120, 40).contains(word));
        a.handle(Key::Esc).unwrap();
        a.render(120, 40);
        a.view.tick += 0.08;
        assert!(a.render(120, 40).plain().contains(word));
        assert!(!settled(&mut a, 120, 40).contains(word));
        assert!(a.folding.is_none() && a.shutting.is_none());
    }
}

#[test]
fn nothing_shines_through_the_details() {
    crate::terminal::know_colors();
    let mut u = sample(now());
    let link = |i: usize| Connection {
        protocol: "TCP".into(),
        remote: format!("192.0.2.{i}:443"),
        state: "ESTABLISHED".into(),
        since: u.snapshot.at,
        ..Default::default()
    };
    let links: Vec<_> = (0..9).map(link).collect();
    let mut a = App::new(u.clone(), 0.);
    a.handle(Key::Char('l')).unwrap();
    settled(&mut a, 150, 42);
    u.snapshot.at += 2;
    u.snapshot.connections = links;
    a.view.live.now = a.view.tick;
    a.accept(u);
    let glows = |a: &mut App| {
        let c = a.render(150, 42);
        (24..39).any(|y| c.painted(60, y))
    };
    assert!(!glows(&mut a));
    a.view.open[OVERVIEW] = false;
    settled(&mut a, 150, 42); // the same rows do glow where they can be seen
    assert!(glows(&mut a));
}

#[test]
fn it_opens_with_what_was_recorded_before() {
    let dir = std::env::temp_dir().join(format!("overtop-remember-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let (path, at) = (dir.join("db"), now());
    let mut db = Store::open(&path, true).unwrap();
    let link = |s: &mut Snapshot| {
        s.connections.push(Connection {
            pid: Some(200),
            protocol: "TCP".into(),
            remote: "192.0.2.1:443".into(),
            state: "ESTABLISHED".into(),
            since: at - 7300,
            ..Default::default()
        });
    };
    for ago in [
        390, 380, 200, 190, 180, 170, 160, 150, 140, 130, 120, 110, 100, 90,
    ]
    .into_iter()
    .chain((1..9).rev().map(|i| i * 10))
    {
        let mut s = sample(at - ago).snapshot;
        link(&mut s);
        db.save(&s, &[], &Settings::default()).unwrap();
    }
    let mut u = sample(at);
    link(&mut u.snapshot);
    let mut a = App::new(u, 50.);
    a.saved = Some(path);
    a.remember().unwrap();
    assert_eq!(a.frames.len(), 21); // only up to the pause
    assert!((a.view.watched() - 200.).abs() < 0.01);
    assert_eq!(a.view.apps["Studio"].trend.len(), 21);
    assert_eq!(a.view.load[0].back().unwrap().0, 50.);
    assert!(a.view.lag(&a.view.load[0]) < 1.);
    assert!(a.render(150, 42).plain().contains("2h 1m+"));
    a.view.live.pulse_in([1., 2., 3.]); // the fast meter goes on where the samples end
    assert_eq!(a.view.load[0].len(), 22);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn system_shows_memory_and_every_drive() {
    let gib = 1u64 << 30;
    let mut u = sample(now());
    let h = &mut u.snapshot.hardware;
    (h.ram_used, h.ram_total, h.cached) = (12 * gib, 48 * gib, Some(24 * gib));
    (h.swap_used, h.swap_total) = (gib, 4 * gib);
    (h.disk_used, h.disk_total) = (Some(300 * gib), Some(900 * gib));
    let mut a = App::new(u.clone(), 0.);
    a.change(SYSTEM, 0);
    let line = |text: &str, name: &str| -> Option<String> {
        let found = text.lines().find(|l| l.contains(name))?;
        Some(found[found.find(name)?..].to_string())
    };
    // A sample from before drives were listed still knows the main one.
    let old = settled(&mut a, 150, 42);
    assert!(line(&old, "root ").unwrap().contains("300G   33%"), "{old}");
    assert!(line(&old, "Free ").is_none());
    for (name, value) in [
        ("Memory · Free", format!("{} bytes", 6 * gib)),
        (
            "Storage · /",
            format!("{} of {} bytes", 300 * gib, 900 * gib),
        ),
        (
            "Storage · /mnt/Photos",
            format!("{} of {} bytes", 50 * gib, 100 * gib),
        ),
    ] {
        u.snapshot.system.push(Metric {
            name: name.into(),
            value,
        });
    }
    let mut a = App::new(u, 0.);
    a.change(SYSTEM, 0);
    for (w, h) in [(150, 42), (80, 24)] {
        let text = settled(&mut a, w, h);
        for (name, value) in [
            ("Used ", "12G   25%"),
            ("Available ", "36G   75%"),
            ("Cached ", "24G   50%"),
            ("Free ", "6.0G   12%"),
            ("Swap ", "1.0G   25%"),
            ("root ", "300G   33%"),
            ("Photos ", "50G   50%"),
        ] {
            let l = line(&text, name).unwrap_or_default();
            assert!(l.contains(value), "{name} {l}\n{text}");
        }
        assert!(!text.contains("Overlook"));
    }
    // Both can be reached with the keys and opened.
    a.view.pick[SYSTEM] = "Memory".into();
    a.handle(Key::Char('j')).unwrap();
    assert_eq!(a.view.pick[SYSTEM], "Storage");
    a.handle(Key::Enter).unwrap();
    assert!(settled(&mut a, 150, 42).contains("read and written"));
}
