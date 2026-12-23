use super::*;
use std::os::unix::{fs::symlink, net::UnixListener};

#[test]
fn manager_commands_are_per_user_and_require_the_right_job() {
    for (mac, response, args) in [
        (
            true,
            "\tpath = /test/job\n\tstate = running\n\tprogram = /test/overtop\n\tpid = 42",
            vec!["kickstart", "-k", "gui/501/local.overtop"],
        ),
        (
            false,
            "FragmentPath=/test/job\nActiveState=active\nMainPID=42\nNeedDaemonReload=no",
            vec![
                "--user",
                "--no-ask-password",
                "--no-pager",
                "restart",
                "overtop.service",
            ],
        ),
    ] {
        let manager = Manager {
            uid: 501,
            mac,
            definition: "/test/job".into(),
        };
        assert_eq!(manager.command(true).get_args().collect::<Vec<_>>(), args);
        let pid = |s: &str| manager.running_pid(s, Some(Path::new("/test/overtop")));
        assert_eq!(pid(response), Some(42));
        assert_eq!(pid(&response.replace("/test/job", "/unrelated/job")), None);
        assert_eq!(pid(&response.replace("42", "0")), None);
        assert_eq!(
            pid(&response
                .replace("running", "waiting")
                .replace("active", "failed")),
            None
        );
        if mac {
            assert_eq!(pid(&response.replace("/test/overtop", "/other")), None);
            let (unload, load) = manager.registration();
            assert_eq!(
                unload.get_args().collect::<Vec<_>>(),
                ["bootout", "gui/501/local.overtop"]
            );
            assert_eq!(
                load.get_args().collect::<Vec<_>>(),
                ["bootstrap", "gui/501", "/test/job"]
            );
        } else {
            assert_eq!(pid(&format!("{response}\nDropInPaths=/custom")), None);
            assert_eq!(pid(&response.replace("=no", "=yes")), None);
        }
    }
}

#[test]
fn reregister_waits_for_unload_and_retries_a_transient_bootstrap_failure() {
    let manager = Manager {
        uid: 501,
        mac: true,
        definition: "/test/job".into(),
    };
    let mut steps = [
        ("bootout", Ok(vec![])),
        ("print", Ok(b"state = stopping".to_vec())),
        ("print", Err("absent".into())),
        ("bootstrap", Err("busy".into())),
        ("print", Err("absent".into())),
        ("bootstrap", Ok(vec![])),
    ]
    .into_iter();
    manager
        .reregister(|cmd, _, _| {
            let (action, response) = steps.next().unwrap();
            assert_eq!(cmd.get_args().next().unwrap(), action);
            response
        })
        .unwrap();
    assert_eq!(steps.len(), 0);
}

#[test]
fn service_is_print_only_and_mutations_are_not_queries() {
    assert_eq!(
        crate::cli::run(&["service".into()]).unwrap(),
        config::service().unwrap()
    );
    for action in ["restart", "upgrade"] {
        let args = ["service".into(), action.into(), "--json".into()];
        assert!(crate::cli::Query::parse(&args, 123).is_err());
    }
}

#[test]
fn only_accept_an_exact_template_for_this_environment() {
    let mac = cfg!(target_os = "macos");
    let target = Path::new("/test/a &lt; < > 10%/overtop");
    let text = config::service_for(target).unwrap();
    assert_eq!(installed(&format!("{text}\n"), mac).unwrap(), target);
    assert!(installed(&text.replace("daemon", "config"), mac).is_err());
    assert!(installed(&format!("{text}more"), mac).is_err());
    assert!(installed(&config::service_for(Path::new("/test/other")).unwrap(), mac).is_err());
}

#[test]
fn health_identifies_the_socket_server() {
    let path = env::temp_dir().join(format!("ot-peer-{}", std::process::id()));
    let _listener = UnixListener::bind(&path).unwrap();
    let socket = UnixStream::connect(&path).unwrap();
    fs::remove_file(&path).unwrap();
    assert_eq!(peer_pid(&socket), Some(std::process::id()));
}

#[test]
fn upgrade_is_atomic_and_recovers_only_its_own_files() {
    let dir = env::temp_dir().join(format!("ot-upgrade-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    let uid = dir.metadata().unwrap().uid();
    let target = dir.join("overtop");
    let next = dir.join("overtop.next");
    let backup = dir.join("overtop.previous");
    let source = dir.join("build");
    let build_path = Some(source.as_path());
    let never = || panic!("a failed preflight must not restart anything");
    assert!(apply(None, &target, uid, never).is_err());
    fs::write(&target, "old").unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(
        apply(None, &target, uid, never)
            .unwrap_err()
            .contains("not executable")
    );
    fs::set_permissions(&target, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(apply(None, &target, uid, || Ok(13)).unwrap(), 13);
    assert!(apply(Some(&target), &target, uid, never).is_err());
    let link = dir.join("link");
    symlink(&target, &link).unwrap();
    assert!(
        apply(None, &link, uid, never)
            .unwrap_err()
            .contains("links")
    );
    fs::write(&source, "#!/bin/sh\nexit 1\n").unwrap();
    assert!(
        apply(build_path, &target, uid, never)
            .unwrap_err()
            .contains("validation")
    );
    assert!(!next.exists());
    // Stub only the print-only executable handshake. No service manager is invoked.
    let build = format!(
        "#!/bin/sh\n[ \"$1\" = service ] || exit 1\n/bin/cat <<'END'\n{}\nEND\n",
        config::service_for(&next).unwrap()
    );
    fs::write(&source, &build).unwrap();
    symlink(&target, &next).unwrap();
    assert!(apply(build_path, &target, uid, never).is_err());
    assert!(next.is_symlink());
    fs::remove_file(&next).unwrap();
    fs::write(&backup, "unrelated").unwrap();
    assert!(apply(build_path, &target, uid, never).is_err());
    assert_eq!(fs::read_to_string(&backup).unwrap(), "unrelated");
    fs::remove_file(&backup).unwrap();
    assert_eq!(fs::read_to_string(&target).unwrap(), "old");
    for recovered in [true, false] {
        let mut calls = 0;
        let error = apply(build_path, &target, uid, || {
            calls += 1;
            if calls == 1 {
                assert_eq!(fs::read_to_string(&target).unwrap(), build);
                assert_eq!(fs::read_to_string(&backup).unwrap(), "old");
                Err("health check failed".into())
            } else {
                assert_eq!(fs::read_to_string(&target).unwrap(), "old");
                if recovered {
                    Ok(42)
                } else {
                    Err("restart failed".into())
                }
            }
        })
        .unwrap_err();
        assert_eq!(calls, 2);
        assert!(error.contains(if recovered {
            "restored and running"
        } else {
            "restart unconfirmed"
        }));
        assert!(!next.exists() && !backup.exists());
    }
    let old = File::open(&target).unwrap();
    let original = old.metadata().unwrap();
    assert!(unchanged(&target, uid, &original).is_ok());
    assert_eq!(apply(build_path, &target, uid, || Ok(42)).unwrap(), 42);
    assert!(unchanged(&target, uid, &original).is_err());
    assert_eq!(io::read_to_string(old).unwrap(), "old");
    assert_eq!(fs::read_to_string(&target).unwrap(), build);
    assert!(!next.exists() && !backup.exists());
    fs::remove_dir_all(dir).unwrap();
}
