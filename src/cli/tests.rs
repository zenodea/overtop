use super::*;

fn args(line: &str) -> Vec<String> {
    line.split_whitespace().map(String::from).collect()
}

fn render(line: &str, snapshot: Snapshot) -> String {
    Query::parse(&args(line), 123)
        .unwrap()
        .snapshot(snapshot)
        .unwrap()
}

#[test]
fn validate_before_reading_data() {
    for line in [
        "unknown",
        "network missing",
        "inspect",
        "inspect --pid 0",
        "inspect --pid 4294967296",
        "inspect --pid 1 --kill",
        "processes --sort name",
        "status --since 1h",
        "doctor --pid 1",
        "history --limit 1001",
        "history --limit 0",
        "history --kind missing",
        "history --severity high",
        "history --category unknown",
        "detections --category",
        "processes --category security",
        "history --since 200 --at 100",
        "history --since 99999999999999999d",
        "history --since 0h",
        "history --query --json",
        "system logs --kind network",
        "history --limit 2 --limit 1",
        "hardware --limit 1",
        "hardware --since 24h --limit 101",
        "privacy --at -1",
        "config --query foo",
    ] {
        assert!(Query::parse(&args(line), 123).is_err(), "{line}");
    }
    assert_eq!(
        error("bad\n\"option\""),
        r#"{"schema_version":1,"ok":false,"error":"bad\u000a\"option\""}"#
    );
    assert!(!run(&args("bogus\x1b[0m")).unwrap_err().contains('\x1b'));
}

#[test]
fn event_windows_and_filters() {
    let argv = args(
        "--json history --kind privacy --at 100000 --since 24h --severity warning --query mic --limit 3",
    );
    let q = Query::parse(&argv, 200000).unwrap();
    assert_eq!(q.range, Some((13600, 100000)));
    assert_eq!(q.event_kind, Some("privacy"));
    assert_eq!((q.query, q.severity, q.limit), ("mic", "warning", 3));
    assert!(q.json);
    for (cmd, kind) in [
        ("privacy history", "privacy"),
        ("network history", "network"),
        ("system logs", "log"),
        ("detections", "detection"),
    ] {
        let argv = args(&format!("{cmd} --since 20"));
        let q = Query::parse(&argv, 123).unwrap();
        assert_eq!(q.range, Some((20, 123)));
        assert_eq!(q.event_kind, Some(kind));
    }
}

#[test]
fn finding_categories_use_rule_identifiers_in_both_formats() {
    for (kind, action, category) in [
        ("detection", "threshold", "performance"),
        ("detection", "anomaly", "performance"),
        ("detection", "first_seen", "privacy"),
        ("detection", "overlap", "privacy"),
        ("detection", "ip_match", "security"),
        ("monitoring", "gap", "monitoring"),
    ] {
        let argv = args(&format!("detections --category {category}"));
        let q = Query::parse(&argv, 123).unwrap();
        assert_eq!((q.event_kind, q.category), (Some(kind), Some(category)));
        let event = Event::new(1, kind, action, "Test");
        assert!(human::event(&event).contains(category));
        assert!(
            event
                .json()
                .contains(&format!(r#""category":"{category}""#))
        );
    }
    let raw = Event::new(1, "privacy", "opened", "Camera");
    assert!(raw.json().contains(r#""category":null"#));
}

#[test]
fn process_projection_is_sorted_then_limited_with_unknowns_last() {
    let mut s = Snapshot {
        at: 123,
        ..Default::default()
    };
    s.source("Processes", "partial", "limited");
    for (pid, name, tx_bps) in [
        (1, "editor", None),
        (3, "app", Some(99)),
        (4, "Editor", Some(8)),
        (2, "editor", Some(8)),
    ] {
        s.processes.push(Process {
            pid,
            name: name.into(),
            tx_bps,
            ..Default::default()
        });
    }
    let rows = vec![s.process(2).unwrap().clone(), s.process(4).unwrap().clone()];
    let expected = format!(
        r#"{{"schema_version":1,"ok":true,"command":"processes","at":123,"sources":{},"data":{}}}"#,
        s.sources.json(),
        rows.json()
    );
    assert_eq!(
        render("processes --sort upload --query EDIT --limit 2 --json", s),
        expected
    );
}

#[test]
fn active_is_not_a_grant_and_listeners_are_not_established() {
    let mut s = Snapshot::default();
    for status in ["open", "streaming", "granted", "unknown"] {
        s.access.push(Access {
            status: status.into(),
            ..Default::default()
        });
    }
    for state in ["LISTEN", "UNCONN", "ESTABLISHED"] {
        s.connections.push(Connection {
            state: state.into(),
            ..Default::default()
        });
    }
    let active = render("privacy --json", s.clone());
    assert!(active.contains("streaming") && active.contains("open"));
    assert!(!active.contains("granted") && !active.contains("unknown"));
    let listeners = render("network listeners --json", s);
    assert!(listeners.contains("LISTEN") && listeners.contains("UNCONN"));
    assert!(!listeners.contains("ESTABLISHED"));
}

#[test]
fn inspect_preserves_identity_gaps_and_escapes_terminal_controls() {
    let p = Process {
        pid: 12,
        start: 1,
        name: "bad\n\x1b[2J\u{202e}".into(),
        ..Default::default()
    };
    let s = Snapshot {
        at: 2,
        processes: vec![p.clone()],
        ..Default::default()
    };
    let text = render("inspect --pid 12", s.clone());
    assert!(text.contains("bad��[2J�"));
    let argv = args("inspect --pid 12 --since 2m --json");
    let series = Query::parse(&argv, 123).unwrap().series(vec![
        s,
        Snapshot {
            at: 3,
            ..Default::default()
        },
    ]);
    assert_eq!(
        series,
        format!(
            r#"[{{"at":2,"process":{}}},{{"at":3,"process":null}}]"#,
            p.json()
        )
    );
}
