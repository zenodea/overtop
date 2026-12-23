//! One optional writer. The socket only sends a current observation; it cannot accept commands.
mod fingerprints;

use crate::{codec::Value, config, detect::Engine, model::*, store::Store};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::unix::{
    fs::{MetadataExt, OpenOptionsExt},
    net::{UnixListener, UnixStream},
};
use std::path::PathBuf;
use std::sync::{
    Arc, RwLock,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Default)]
struct Collectors {
    #[cfg(target_os = "linux")]
    host: crate::linux::Collector,
    #[cfg(target_os = "linux")]
    privacy: crate::privacy::Collector,
    #[cfg(target_os = "linux")]
    network: crate::network::Collector,
    #[cfg(target_os = "linux")]
    system: crate::system::Collector,
    #[cfg(target_os = "macos")]
    host: crate::macos::Collector,
}
impl Collectors {
    fn sample(&mut self, cfg: &Settings, events: &mut Vec<Event>) -> Snapshot {
        let mut s = Snapshot {
            at: now(),
            ..Snapshot::default()
        };
        self.host.sample(&mut s, cfg, events);
        #[cfg(target_os = "linux")]
        {
            if cfg.privacy {
                self.privacy.sample(&mut s, cfg, events);
            }
            // Also tick while disabled so pre-disable counters cannot bleed into new rates.
            self.network.sample(&mut s, cfg, events);
            self.system.sample(&mut s, cfg, events);
        }
        if !cfg.privacy {
            s.source("Privacy", "disabled", "Disabled in settings");
        }
        if !cfg.network && !s.sources.iter().any(|source| source.name == "Network") {
            s.source("Network", "disabled", "Disabled in settings");
        }
        s
    }
}

fn socket_path() -> PathBuf {
    config::db_path().with_extension("sock")
}
fn read_daemon(interval: u64) -> Result<Option<Snapshot>, String> {
    checked_daemon(interval, |_| true)
}

pub(crate) fn checked_daemon(
    interval: u64,
    verify: impl FnOnce(&UnixStream) -> bool,
) -> Result<Option<Snapshot>, String> {
    let mut socket = match UnixStream::connect(socket_path()) {
        Ok(socket) => socket,
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
            ) =>
        {
            return Ok(None);
        }
        Err(e) => return Err(format!("Cannot connect to monitoring service: {e}")),
    };
    if !verify(&socket) {
        return Err("Monitoring socket does not belong to the managed daemon".into());
    }
    socket
        .set_read_timeout(Some(Duration::from_secs(2)))
        .map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    Read::by_ref(&mut socket)
        .take(32 * 1024 * 1024)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    let s =
        Snapshot::decode(&bytes).ok_or("Incompatible live sample; update/restart the daemon")?;
    if now().abs_diff(s.at) > (interval * 3).max(10) {
        return Err("Monitoring service has stopped sending fresh observations".into());
    }
    Ok(Some(s))
}

/// Read-only requests never write to the store or start a service.
pub fn live() -> Result<Snapshot, String> {
    let mut cfg = config::load()?;
    if let Some(s) = read_daemon(cfg.interval)? {
        return Ok(s);
    }
    cfg.notifications = false;
    let mut collectors = Collectors::default();
    collectors.sample(&cfg, &mut Vec::new());
    thread::sleep(Duration::from_millis(250));
    let mut s = collectors.sample(&cfg, &mut Vec::new());
    s.source(
        "History",
        "disabled",
        "Standalone sample; run overtop daemon to record history",
    );
    Ok(s)
}

fn read_history() -> Result<Vec<Event>, String> {
    let path = config::db_path();
    if !path.try_exists().map_err(|e| e.to_string())? {
        return Ok(vec![]);
    }
    let db = Store::open(&path, false)?;
    let mut events = Vec::new();
    // Network/process churn should not hide the most recent use of a device.
    for (kind, limit) in [
        ("privacy", 1000),
        ("detection", 500),
        ("monitoring", 50),
        ("action", 100),
        ("log", 200),
        ("system", 200),
        ("network", 400),
        ("process", 200),
    ] {
        events.extend(db.events(0, now(), kind, "", limit)?);
    }
    events.sort_by_key(|e| std::cmp::Reverse(e.at));
    Ok(events)
}

#[derive(Clone)]
pub(crate) struct Update {
    pub snapshot: Snapshot,
    pub events: Vec<Event>,
    pub persistent: bool,
    pub cfg: Settings,
}

const SETTINGS: &str = "Settings file";
/// A typo must not end monitoring. Keep the last good settings until the file reads well again,
/// and report each new problem once.
fn reload(last: Settings, broken: &mut String, events: &mut Vec<Event>) -> Settings {
    let (cfg, problem) = match config::load() {
        Ok(cfg) => (cfg, String::new()),
        Err(e) => (last, e),
    };
    if *broken != problem {
        let mut e = if problem.is_empty() {
            Event::new(now(), "monitoring", "restored", "Settings file works again")
        } else {
            let title = "Settings file has a mistake · using the previous settings";
            let mut e = Event::new(now(), "monitoring", "failed", title);
            e.level = "warning".into();
            e
        };
        e.detail = problem.clone();
        events.push(e);
        *broken = problem;
    }
    cfg
}

/// The UI never blocks on a collector. Standalone observations only live in memory.
pub(crate) fn subscribe() -> mpsc::Receiver<Result<Update, String>> {
    let (tx, rx) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let mut previous_mode = None;
        let mut collectors = Collectors::default();
        let mut events = Vec::new();
        let mut engine = Engine::new(&[]);
        let mut last_at: i64 = 0;
        let mut settings = None;
        let mut broken = String::new();
        loop {
            let tick = Instant::now();
            let mut interval = 2;
            let result = (|| {
                let mut batch = Vec::new();
                let cfg = match settings.take() {
                    None => config::load()?,
                    Some(last) => reload(last, &mut broken, &mut batch),
                };
                settings = Some(cfg.clone());
                interval = cfg.interval;
                let shared = read_daemon(interval)?;
                let persistent = shared.is_some();
                if previous_mode != Some(persistent) {
                    collectors = Collectors::default();
                    events = read_history()?;
                    engine = Engine::new(&events);
                    previous_mode = Some(persistent);
                    last_at = 0;
                }
                let mut snapshot = if let Some(s) = shared {
                    if last_at != 0 && s.at != last_at {
                        let db = Store::open(&config::db_path(), false)?;
                        // Journal events arrive after their original timestamp. Replace the
                        // entire lag window so they aren't missed or counted twice.
                        let since = last_at.saturating_sub(60);
                        let mut latest = db.events(since, s.at, "", "", 6000)?;
                        events.retain(|event| event.at < since);
                        latest.append(&mut events);
                        events = latest;
                    }
                    last_at = s.at;
                    s
                } else {
                    let mut s = collectors.sample(&cfg, &mut batch);
                    engine.update(&mut s, &cfg, &mut batch);
                    batch.reverse();
                    batch.append(&mut events);
                    batch.sort_by_key(|e| std::cmp::Reverse(e.at));
                    events = batch;
                    s
                };
                if !broken.is_empty() && !snapshot.sources.iter().any(|s| s.name == SETTINGS) {
                    snapshot.source(SETTINGS, "partial", &broken);
                }
                let mut counts = std::collections::HashMap::new();
                events.retain(|e| {
                    let n = counts.entry(e.kind.clone()).or_insert(0);
                    *n += 1;
                    *n <= 1000
                });
                Ok(Update {
                    snapshot,
                    events: events.clone(),
                    persistent,
                    cfg,
                })
            })();
            if tx.send(result).is_err() {
                break;
            }
            thread::sleep(Duration::from_secs(interval).saturating_sub(tick.elapsed()));
        }
    });
    rx
}

static STOP: AtomicBool = AtomicBool::new(false);
extern "C" fn stop(_: i32) {
    STOP.store(true, Ordering::Relaxed);
}

struct Server {
    _lock: File,
    path: PathBuf,
    data: Arc<RwLock<Arc<Vec<u8>>>>,
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}
impl Server {
    fn start(s: &Snapshot, lock: File) -> Result<Self, String> {
        let path = socket_path();
        if let Ok(m) = path.symlink_metadata() {
            use std::os::unix::fs::FileTypeExt;
            if !m.file_type().is_socket() {
                return Err("Live socket path occupied by a non-socket file".into());
            }
            fs::remove_file(&path).map_err(|e| e.to_string())?;
        }
        let listener =
            UnixListener::bind(&path).map_err(|e| format!("Could not create local socket: {e}"))?;
        let data = Arc::new(RwLock::new(Arc::new(s.encode())));
        let current = data.clone();
        thread::spawn(move || {
            for accepted in listener.incoming() {
                let Ok(mut client) = accepted else {
                    continue;
                };
                let bytes = current.read().unwrap().clone();
                if client
                    .set_write_timeout(Some(Duration::from_millis(500)))
                    .is_ok()
                {
                    let _ = client.write_all(&bytes);
                }
            }
        });
        Ok(Self {
            _lock: lock,
            path,
            data,
        })
    }
}

fn exclusive_writer() -> Result<File, String> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::DirBuilderExt;
    unsafe extern "C" {
        fn flock(fd: i32, operation: i32) -> i32;
        fn geteuid() -> u32;
    }
    let path = config::db_path();
    let parent = path.parent().ok_or("Invalid data directory")?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)
        .map_err(|e| e.to_string())?;
    let m = parent.symlink_metadata().map_err(|e| e.to_string())?;
    if !m.is_dir() || m.mode() & 0o077 != 0 || m.uid() != unsafe { geteuid() } {
        return Err("History requires a private data directory owned by you (mode 0700)".into());
    }
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path.with_extension("lock"))
        .map_err(|e| e.to_string())?;
    // LOCK_EX | LOCK_NB on Linux and Darwin. Keep file alive for the entire daemon lifetime.
    if unsafe { flock(file.as_raw_fd(), 2 | 4) } != 0 {
        return Err("Cannot acquire history lock; is a daemon already running?".into());
    }
    Ok(file)
}

pub(crate) fn clear_history(kind: &str) -> Result<(), String> {
    let _lock = exclusive_writer()?;
    let path = config::db_path();
    if !path.is_file() {
        return Err("No saved history to erase".into());
    }
    Store::open(&path, true)?.clear(kind)
}

pub fn daemon() -> Result<(), String> {
    unsafe extern "C" {
        fn signal(sig: i32, handler: usize) -> usize;
    }
    let mut lock = Some(exclusive_writer()?);
    let mut cfg = config::load()?;
    let mut db = Store::open(&config::db_path(), true)?;
    let mut collectors = Collectors::default();
    let mut engine = Engine::new(&read_history()?);
    let mut fingerprints = fingerprints::Cache::default();
    let last = db.snapshot(now())?;
    let mut server: Option<Server> = None;
    let mut initial = Event::new(now(), "monitoring", "started", "Monitoring service started");
    initial.detail = match last {
        Some(s) => format!(
            "Previous saved sample at {}. Continuity across restarts is unknown.",
            s.at
        ),
        None => "No earlier snapshot in this store".into(),
    };
    let mut events = vec![initial];
    let mut broken = String::new();
    unsafe {
        signal(2, stop as *const () as usize);
        signal(15, stop as *const () as usize);
    }
    loop {
        let start = Instant::now();
        let mut s = collectors.sample(&cfg, &mut events);
        s.source(
            "History",
            "ok",
            "Private SQLite history · monitoring service",
        );
        if !broken.is_empty() {
            s.source(SETTINGS, "partial", &broken);
        }
        engine.update(&mut s, &cfg, &mut events);
        #[cfg(target_os = "macos")]
        let destinations = collectors.host.destinations();
        #[cfg(target_os = "linux")]
        let destinations = &collectors.network.destinations;
        fingerprints.update(&s, &mut events);
        db.save_with_destinations(&s, &events, &cfg, destinations)?;
        events.clear();
        if let Some(server) = &server {
            *server.data.write().unwrap() = Arc::new(s.encode());
        } else {
            server = Some(Server::start(&s, lock.take().unwrap())?);
        }
        while start.elapsed() < Duration::from_secs(cfg.interval) && !STOP.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(100));
        }
        if STOP.load(Ordering::Relaxed) {
            let end = Event::new(now(), "monitoring", "stopped", "Monitoring service stopped");
            db.save(&s, &[end], &cfg)?;
            return Ok(());
        }
        cfg = reload(cfg, &mut broken, &mut events);
    }
}
