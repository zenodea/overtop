use super::*;

#[test]
fn parse_device_drops_and_errors_from_both_directions() {
    let dev = interface(" eth0: 4321 12 3 4 0 0 0 0 9876 54 7 8 0 0 0 0").unwrap();
    assert_eq!(dev.name, "eth0");
    assert_eq!(
        (dev.rx, dev.tx, dev.rx_packets, dev.tx_packets),
        (4321, 9876, 12, 54)
    );
    assert_eq!((dev.errors, dev.drops), (10, 12));
    assert!(interface("lo: 1 2").is_none());
    assert_eq!(rate(10, 20, 2.0), None);
    assert_eq!(rate(10, 10, 2.0), Some(0));
    assert_eq!(rate(10, 0, 0.0), None);
}

#[test]
fn proc_socket_formats() {
    let local = u32::from_ne_bytes([127, 0, 0, 1]);
    let row = format!("0: {local:08X}:1F90 00000000:0000 0A 0:0 0:0 0 1000 0 1234 0");
    let (key, state) = socket(&row, "TCP").unwrap();
    assert_eq!(key.local.to_string(), "127.0.0.1:8080");
    assert_eq!(key.remote.to_string(), "0.0.0.0:0");
    assert_eq!(state, "LISTEN");
    assert_eq!(key.inode, 1234);

    let last = u32::from_ne_bytes([0, 0, 0, 1]);
    let row = format!(
        "3: {:024X}{last:08X}:0035 {:032X}:0000 07 0:0 0:0 0 1000 0 456 0",
        0, 0
    );
    let (key, state) = socket(&row, "UDP").unwrap();
    assert_eq!(key.local.to_string(), "[::1]:53");
    assert_eq!(key.remote.to_string(), "[::]:0");
    assert_eq!(state, "UNCONN");
    assert_eq!(key.inode, 456);
    assert!(socket("0: 123:45", "TCP").is_none());
}

#[test]
fn stable_sockets_keep_since_and_process_rates_exclude_transfers() {
    let (key, state) = socket(
        "0: 00000000:0001 00000000:0002 01 0:0 0:0 0 1000 0 1234",
        "TCP",
    )
    .unwrap();
    let mut p = Process {
        pid: 42,
        start: 5,
        name: "app".into(),
        ..Default::default()
    };
    let first = Some(Bytes { rx: 200, tx: 100 });
    let second = Some(Bytes { rx: 500, tx: 150 });
    let (c, old) = observe(&key, state, None, first, Some(&mut p), 10, 0.0);
    assert_eq!(c.rx_bps, None);
    assert_eq!(p.tx_bps, None);
    let (c, _) = observe(&key, state, Some(&old), second, Some(&mut p), 12, 2.0);
    assert_eq!(c.since, 10);
    assert_eq!((c.pid, c.app.as_str()), (Some(42), "app"));
    assert_eq!((c.rx_bps, c.tx_bps), (Some(150), Some(25)));
    assert_eq!((p.rx_bps, p.tx_bps), (Some(150), Some(25)));
    let other = Socket { inode: 5678, ..key };
    observe(&other, state, Some(&old), second, Some(&mut p), 12, 2.0);
    assert_eq!((p.rx_bps, p.tx_bps), (Some(300), Some(50)));
    p.start += 1;
    p.tx_bps = None;
    let (c, _) = observe(&key, state, Some(&old), second, Some(&mut p), 12, 2.0);
    assert_eq!(c.tx_bps, Some(25));
    assert_eq!(p.tx_bps, None);
}

#[test]
fn disabled_discards_baseline_and_emits_no_network_data() {
    let mut collector = Collector {
        sampled: Some(Instant::now()),
        ..Default::default()
    };
    let mut s = Snapshot::default();
    let cfg = Settings {
        network: false,
        detailed: true,
        ..Default::default()
    };
    collector.sample(&mut s, &cfg, &mut vec![]);
    assert!(collector.sampled.is_none());
    assert!(s.connections.is_empty() && s.interfaces.is_empty() && s.system.is_empty());
    assert_eq!(s.sources[0].state, "disabled");
}

#[test]
fn interface_packet_rates_use_interval_and_omit_undefined_means() {
    let mut before = Interface {
        name: "test0".into(),
        rx: 9999,
        rx_packets: 20,
        tx: 1500,
        tx_packets: 1,
        ..Default::default()
    };
    let mut after = before.clone();
    after.rx += 300;
    after.rx_packets += 5;
    let mut metrics = vec![];
    packet_deltas(&after, &before, 2.0, &mut metrics);
    assert_eq!(metrics.len(), 3);
    assert_eq!(metrics[0].name, "Network · test0 RX packets/s");
    assert_eq!(metrics[0].value, "2.50");
    assert_eq!(metrics[1].name, "Network · test0 RX mean B/pkt");
    assert_eq!(metrics[1].value, "60.0");
    assert_eq!(metrics[2].name, "Network · test0 TX packets/s");
    assert_eq!(metrics[2].value, "0.00");
    metrics.clear();
    packet_deltas(&after, &before, 0.0, &mut metrics);
    before.rx = u64::MAX;
    before.tx_packets = u64::MAX;
    packet_deltas(&after, &before, 1.0, &mut metrics);
    assert!(metrics.is_empty());
}

#[test]
fn diagnostic_counters_use_names_not_field_offsets() {
    let mut metrics = Vec::new();
    counters(
        "Tcp: OutRsts Other InSegs RetransSegs\nTcp: 3 -1 99 4\nUdp6NoPorts\t5\n",
        &mut metrics,
    );
    let data: Vec<_> = metrics
        .iter()
        .map(|m| (m.name.as_str(), m.value.as_str()))
        .collect();
    assert_eq!(
        data,
        [
            ("Network · TCP resets sent", "3"),
            ("Network · TCP segments received", "99"),
            ("Network · TCP retransmitted segments", "4"),
            ("Network · UDPv6 closed port drops", "5")
        ]
    );
}

#[test]
#[ignore = "requires live Linux procfs and SOCK_DIAG"]
fn live() {
    let mut collector = Collector::default();
    for detailed in [false, true] {
        let mut s = Snapshot {
            at: now(),
            ..Default::default()
        };
        for item in fs::read_dir("/proc").unwrap().flatten() {
            if let Ok(pid) = item.file_name().to_string_lossy().parse() {
                s.processes.push(Process {
                    pid,
                    ..Default::default()
                });
            }
        }
        let cfg = Settings {
            detailed,
            ..Settings::default()
        };
        collector.sample(&mut s, &cfg, &mut vec![]);
        eprintln!("sources: {:?}", s.sources);
        eprintln!(
            "{} sockets, {} owned, {} measured, {} processes measured",
            s.connections.len(),
            s.connections.iter().filter(|c| c.pid.is_some()).count(),
            s.connections.iter().filter(|c| c.tx_bps.is_some()).count(),
            s.processes.iter().filter(|p| p.tx_bps.is_some()).count()
        );
        assert!(!s.interfaces.is_empty());
        assert_eq!(s.interfaces.iter().any(|i| i.rx_bps.is_some()), detailed);
        assert_eq!(!s.system.is_empty(), detailed);
        if detailed {
            assert!(s.system.iter().any(|m| m.name.ends_with("packets/s")));
            let tcp_metrics: Vec<_> = s
                .system
                .iter()
                .filter(|m| m.name.contains("min/med/max") || m.name.contains("live retransmits"))
                .collect();
            eprintln!("TCP metrics: {tcp_metrics:?}");
            if s.connections.iter().any(|c| c.tx_bps.is_some()) {
                assert!(!tcp_metrics.is_empty());
            }
        }
        assert!(s.sources.iter().all(|src| src.state != "unavailable"));
        std::thread::sleep(Duration::from_millis(50));
    }
}
