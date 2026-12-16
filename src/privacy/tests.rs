use super::*;

#[test]
fn only_capture_device_paths() {
    for (path, resource) in [
        ("/dev/video10", "Camera"),
        ("/dev/input/event0", "Input"),
        ("/dev/input/mice", "Input"),
        ("/dev/snd/pcmC12D3c", "Microphone"),
    ] {
        assert_eq!(device_resource(path), Some(resource));
    }
    for path in [
        "/dev/video",
        "/dev/video12x",
        "/dev/input/event3/log",
        "/dev/snd/controlC0",
        "/dev/snd/pcmC0D0p",
        "/dev/snd/pcmCD1c",
    ] {
        assert_eq!(device_resource(path), None);
    }
}

// No real devices, recording clients or session daemon needed for the graph tests.
const GRAPH: &str = r#"[
  {"id":2,"type":"PipeWire:Interface:Client","info":{"props":{"application.name":"WirePlumber","pipewire.sec.pid":200}}},
  {"id":3,"type":"PipeWire:Interface:Client","info":{"props":{"application.name":"Call","pipewire.sec.pid":300,"application.process.id":"300"}}},
  {"id":4,"type":"PipeWire:Interface:Node","info":{"state":"running","props":{"client.id":2,"media.class":"Audio/Source","node.description":"Headset","device.api":"alsa"}}},
  {"id":5,"type":"PipeWire:Interface:Node","info":{"state":"running","props":{"client.id":"3","media.class":"Stream/Input/Audio","media.name":"Secret call title"}}},
  {"id":6,"type":"PipeWire:Interface:Link","info":{"state":"active","output-node-id":4,"input-node-id":5,"output-port-id":20,"input-port-id":30}},
  {"id":7,"type":"PipeWire:Interface:Link","info":{"state":"active","output-node-id":4,"input-node-id":5,"output-port-id":21,"input-port-id":31}}
]"#;

fn jq_available() -> bool {
    command::output(Command::new("jq").arg("--version"), 400, 256).is_ok()
}

fn graph(graph: &str) -> Vec<Access> {
    let mut s = Snapshot {
        at: 12,
        processes: vec![Process {
            pid: 300,
            name: "browser".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    capture_streams(&mut s, graph.as_bytes().to_vec()).unwrap();
    s.access
}

#[test]
fn resolve_reader_not_producer_and_collapse_channels() {
    if !jq_available() {
        return;
    }
    let access = graph(GRAPH);
    assert_eq!(access.len(), 1);
    let a = &access[0];
    assert_eq!(a.resource, "Microphone");
    assert_eq!(a.status, "streaming");
    assert_eq!(a.permission, "unknown");
    assert_eq!(a.pid, Some(300));
    assert_eq!(a.app, "browser");
    assert_eq!(a.since, 12);
    assert_eq!(a.device, "Headset");
    let conflict = graph(&GRAPH.replace("\"pipewire.sec.pid\":300", "\"pipewire.sec.pid\":200"));
    assert_eq!(conflict[0].pid, None);
    assert_eq!(conflict[0].app, "Call (reported)");
    let portal = GRAPH.replace(
        "\"application.process.id\":\"300\"",
        "\"pipewire.access\":\"portal\"",
    );
    assert_eq!(graph(&portal)[0].pid, None);
    let no_client = graph(&GRAPH.replace("\"client.id\":\"3\"", "\"client.id\":122"));
    assert_eq!(no_client[0].pid, None);
    assert_eq!(no_client[0].app, "Unknown reader");
}

#[test]
fn classify_active_routes_only() {
    if !jq_available() {
        return;
    }
    for (from, to) in [
        ("active", "paused"),
        ("running", "idle"),
        ("Stream/Input/Audio", "Stream/Output/Audio"),
        ("Audio/Source", "Audio/Source/Virtual"),
    ] {
        assert!(graph(&GRAPH.replace(from, to)).is_empty());
    }
    let monitor = GRAPH.replace("Audio/Source", "Audio/Sink");
    assert_eq!(graph(&monitor)[0].resource, "System audio");
    let video = GRAPH.replace("Audio", "Video");
    assert!(graph(&video).is_empty());
    let camera = video.replace("alsa", "v4l2");
    assert_eq!(graph(&camera)[0].resource, "Camera");
    let screen = video.replace("\"device.api\":\"alsa\"", "\"media.role\":\"Screen\"");
    let access = graph(&screen);
    assert_eq!(access[0].resource, "Screen");
    assert_eq!(access[0].device, "Node #4");
    let portal = video.replace(
        "\"application.name\":\"WirePlumber\"",
        "\"application.process.binary\":\"xdg-desktop-portal-hyprland\"",
    );
    assert_eq!(graph(&portal)[0].resource, "Screen");
}

#[test]
fn no_graph_is_not_an_idle_session() {
    for data in ["\n", "[]", "[{}]", "[broken"] {
        assert!(capture_streams(&mut Snapshot::default(), data.as_bytes().to_vec()).is_err());
    }
}

#[test]
fn coverage_without_process_snapshot() {
    let mut s = Snapshot::default();
    assert!(!scan_devices(&mut s));
    assert!(s.access.is_empty());
    assert_eq!(s.sources[0].state, "unavailable");
}

#[test]
fn a_microphone_behind_effects_is_still_a_microphone() {
    if !jq_available() {
        return;
    }
    // Microphone, effect, virtual source, and only then the app.
    let node = |id: u32, props: &str| {
        format!(
            r#"{{"id":{id},"type":"PipeWire:Interface:Node","info":{{"state":"running","props":{{{props}}}}}}}"#
        )
    };
    let link = |from: u32, to: u32| {
        format!(
            r#"{{"id":{},"type":"PipeWire:Interface:Link","info":{{"state":"active","output-node-id":{from},"input-node-id":{to}}}}}"#,
            from * 100 + to
        )
    };
    let source = r#""media.class":"Audio/Source","node.description":"Headset""#;
    let group = r#""node.link-group":"fx""#;
    let effect = format!(r#"{group},"media.category":"Duplex""#);
    let output = format!(r#"{group},"media.class":"Audio/Source/Virtual","node.virtual":true"#);
    let app = r#""client.id":9,"media.class":"Stream/Input/Audio""#;
    let client = r#"{"id":9,"type":"PipeWire:Interface:Client","info":{"props":{"application.name":"Zen","pipewire.sec.pid":1,"application.process.id":300}}}"#;
    let nodes = [
        node(1, source),
        node(2, &effect),
        node(3, &output),
        node(4, app),
    ]
    .join(",");
    let resources = |links: &[String]| {
        let access = graph(&format!("[{client},{nodes},{}]", links.join(",")));
        access
            .into_iter()
            .map(|a| (a.resource, a.app))
            .collect::<Vec<_>>()
    };
    let zen = vec![("Microphone".to_string(), "Zen (reported)".to_string())];
    assert_eq!(resources(&[link(1, 2), link(2, 3), link(3, 4)]), zen);
    // A loopback's two halves share a group and no link.
    assert_eq!(resources(&[link(1, 2), link(3, 4)]), zen);
    // Nothing real feeds it, for example a soundboard.
    assert!(resources(&[link(2, 3), link(3, 4)]).is_empty());
}
