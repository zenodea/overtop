//! No installation, elevation, diagnostic collection, or changes to the developer's profile.
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::PathBuf,
    process::{Child, Command, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};

struct Session {
    home: PathBuf,
    child: Option<Child>,
}
impl Drop for Session {
    fn drop(&mut self) {
        if let Some(p) = self.child.as_mut() {
            let _ = p.kill();
            let _ = p.wait();
        }
        let _ = fs::remove_dir_all(&self.home);
    }
}
impl Session {
    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_overtop"));
        c.env("OVERTOP_HOME", &self.home).args(args);
        c
    }
    fn json(&self, args: &[&str]) -> String {
        let out = self.cmd(args).arg("--json").output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let s = String::from_utf8(out.stdout).unwrap();
        assert!(s.starts_with("{\"schema_version\":1,\"ok\":true,"));
        s
    }
}
#[test]
fn destination_query_is_read_only_and_escapes_app_names() {
    use overtop::{model::*, store::Store};
    let home = std::env::temp_dir().join(format!("ovl-peers-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&home).unwrap();
    let s = Session { home, child: None };
    let path = s.home.join("history.sqlite3");
    let cmd = [
        "network",
        "destinations",
        "--at",
        "100000",
        "--limit",
        "101",
    ];
    assert!(!s.cmd(&cmd).output().unwrap().status.success());
    assert!(!path.exists());
    let mut db = Store::open(&path, true).unwrap();
    for (at, name) in [(100, "old"), (100000, "bad\x1b\n")] {
        let sample = Snapshot {
            at,
            connections: vec![Connection {
                app: name.into(),
                protocol: "TCP".into(),
                remote: "[::1]:443".into(),
                tx_bps: Some(1200),
                ..Default::default()
            }],
            ..Default::default()
        };
        db.save(&sample, &[], &Settings::default()).unwrap();
    }
    let json = s.json(&cmd);
    assert!(json.contains(r#""app":"bad\u001b\u000a""#));
    assert!(json.contains(r#""tx_bytes":null"#) && !json.contains("old"));
    let out = s.cmd(&cmd).output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("bad��") && text.contains("loopback") && !text.contains('\x1b'));
}

#[test]
fn ephemeral_then_persistent_and_readable_after_exit() {
    let home = std::env::temp_dir().join(format!("ovl-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&home).unwrap();
    let mut s = Session { home, child: None };
    fs::write(
        s.home.join("config.conf"),
        "privacy=false\nnetwork=false\ninterval=1\n",
    )
    .unwrap();
    assert!(s.json(&["status"]).contains("Standalone sample"));
    let path = s.home.join("history.sqlite3");
    assert!(!path.exists());
    s.child = Some(s.cmd(&["daemon"]).stdin(Stdio::null()).spawn().unwrap());
    let start = Instant::now();
    while !s.home.join("history.sock").exists() {
        assert!(s.child.as_mut().unwrap().try_wait().unwrap().is_none());
        assert!(start.elapsed() < Duration::from_secs(10));
        sleep(Duration::from_millis(25));
    }
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(s.json(&["doctor"]).contains("Private SQLite history"));
    assert!(s.json(&["privacy"]).contains("\"data\":[]"));
    assert!(s.json(&["network"]).contains("\"data\":[]"));
    assert!(
        s.json(&["status"])
            .contains("\"streams\":0,\"open_handles\":0")
    );
    let another = s.cmd(&["daemon"]).output().unwrap();
    assert!(!another.status.success() && String::from_utf8_lossy(&another.stderr).contains("lock"));
    assert!(
        s.json(&["history", "--kind", "monitoring"])
            .contains("service started")
    );
    assert!(s.json(&["hardware", "--since", "1m"]).contains("ram_total"));
    // A typo keeps the recorder running, with its last good settings and a note in the history.
    let config = s.home.join("config.conf");
    let good = fs::read_to_string(&config).unwrap();
    for (text, note) in [
        (good.replace("interval=1", "interval=oops"), "has a mistake"),
        (good, "works again"),
    ] {
        fs::write(&config, text).unwrap();
        let start = Instant::now();
        while !s.json(&["history", "--kind", "monitoring"]).contains(note) {
            assert!(s.child.as_mut().unwrap().try_wait().unwrap().is_none());
            assert!(start.elapsed() < Duration::from_secs(10), "{note}");
            sleep(Duration::from_millis(100));
        }
    }
    let p = s.child.as_mut().unwrap();
    // Only signal the test's own child, not a process looked up by name.
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    assert_eq!(unsafe { kill(p.id() as i32, 15) }, 0);
    assert!(p.wait().unwrap().success());
    s.child = None;
    assert!(!s.home.join("history.sock").exists());
    assert!(
        s.json(&["history", "--kind", "monitoring"])
            .contains("service stopped")
    );
}
