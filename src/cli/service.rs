//! Manage only the current user's existing Overtop job. Never install or enable it.
use crate::{command, config, runtime};
use std::{
    env,
    fs::{self, File},
    io::{self, Read},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
            net::UnixStream,
        },
    },
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

#[cfg(test)]
mod tests;

struct Manager {
    uid: u32,
    mac: bool,
    definition: PathBuf,
}

impl Manager {
    fn current() -> Result<Self, String> {
        unsafe extern "C" {
            fn getuid() -> u32;
            fn geteuid() -> u32;
        }
        let uid = unsafe { geteuid() };
        if uid == 0 || uid != unsafe { getuid() } {
            return Err("Use your normal account, without elevation".into());
        }
        let home = env::home_dir()
            .filter(|p| p.is_absolute())
            .ok_or("No home directory")?;
        let mac = cfg!(target_os = "macos");
        let definition = if mac {
            home.join("Library/LaunchAgents/local.overtop.plist")
        } else {
            env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| home.join(".config"))
                .join("systemd/user/overtop.service")
        };
        Ok(Self {
            uid,
            mac,
            definition,
        })
    }

    fn command(&self, restart: bool) -> Command {
        if self.mac {
            let mut cmd = Command::new("/bin/launchctl");
            if restart {
                cmd.args(["kickstart", "-k"]);
            } else {
                cmd.arg("print");
            }
            cmd.arg(format!("gui/{}/local.overtop", self.uid));
            cmd
        } else {
            let mut cmd = Command::new("/usr/bin/systemctl");
            cmd.args(["--user", "--no-ask-password", "--no-pager"]);
            if restart {
                cmd.arg("restart");
            } else {
                cmd.args([
                    "show",
                    "--property=ActiveState,MainPID,FragmentPath,DropInPaths,NeedDaemonReload",
                ]);
            }
            cmd.arg("overtop.service");
            cmd
        }
    }

    fn registration(&self) -> (Command, Command) {
        let domain = format!("gui/{}", self.uid);
        let mut unload = Command::new("/bin/launchctl");
        unload.arg("bootout").arg(format!("{domain}/local.overtop"));
        let mut load = Command::new("/bin/launchctl");
        load.arg("bootstrap").arg(domain).arg(&self.definition);
        (unload, load)
    }

    fn reregister(
        &self,
        mut run: impl FnMut(&mut Command, u64, usize) -> Result<Vec<u8>, String>,
    ) -> Result<(), String> {
        let (mut unload, mut load) = self.registration();
        // On rollback a failed bootstrap may have left no job to unload.
        let mut problem = run(&mut unload, 15000, 4096)
            .err()
            .unwrap_or_else(|| "job still loaded".into());
        let start = Instant::now();
        loop {
            // bootout is asynchronous: even a job without a PID can still own the label.
            if run(&mut self.command(false), 2000, 128 * 1024).is_err() {
                match run(&mut load, 5000, 4096) {
                    Ok(_) => return Ok(()),
                    Err(e) => problem = e,
                }
            }
            if start.elapsed() >= Duration::from_secs(15) {
                return Err(format!(
                    "LaunchAgent re-registration failed: {problem}; check launchctl print and bootstrap if absent (docs/service.md)"
                ));
            }
            thread::sleep(Duration::from_millis(250));
        }
    }

    fn running_pid(&self, output: &str, expected: Option<&Path>) -> Option<u32> {
        let field = |prefix: &str| {
            output
                .lines()
                .find_map(|l| l.trim_start().strip_prefix(prefix))
        };
        let (path, pid) = if self.mac {
            if field("state = ")? != "running"
                || expected.is_some_and(|exe| field("program = ").map(Path::new) != Some(exe))
            {
                return None;
            }
            (field("path = ")?, field("pid = ")?)
        } else {
            if field("ActiveState=")? != "active"
                || field("NeedDaemonReload=")? != "no"
                || field("DropInPaths=").is_some_and(|v| !v.is_empty())
            {
                return None;
            }
            (field("FragmentPath=")?, field("MainPID=")?)
        };
        if Path::new(path) != self.definition {
            return None;
        }
        pid.parse().ok().filter(|n| *n > 0)
    }

    fn pid(&self, expected: Option<&Path>) -> Result<u32, String> {
        let bytes = command::output(&mut self.command(false), 2000, 128 * 1024)
            .map_err(|e| format!("Cannot query the installed user service: {e}"))?;
        self.running_pid(&String::from_utf8_lossy(&bytes), expected)
            .ok_or_else(|| "User service is not running from the expected definition; check the manager and reload any edits".into())
    }

    fn restart(
        &self,
        previous: Option<u32>,
        interval: u64,
        changed_binary: bool,
    ) -> Result<u32, String> {
        if self.mac && changed_binary {
            // kickstart can retain the old launch constraint, including on rollback.
            self.reregister(command::output)?;
        } else {
            command::output(&mut self.command(true), 15000, 4096)
                .map_err(|e| format!("User service restart failed: {e}"))?;
        }
        let start = Instant::now();
        loop {
            if let Ok(pid) = self.pid(None)
                && Some(pid) != previous
                && healthy(pid, interval).is_ok()
            {
                return Ok(pid);
            }
            if start.elapsed() >= Duration::from_secs(15) {
                return Err("Restarted service did not provide a fresh sample in time; check manager status and recovery steps in docs/service.md".into());
            }
            thread::sleep(Duration::from_millis(250));
        }
    }
}

// A standalone daemon on the configured socket must not satisfy a service health check.
fn peer_pid(socket: &UnixStream) -> Option<u32> {
    unsafe extern "C" {
        fn getsockopt(fd: i32, level: i32, option: i32, data: *mut i32, len: *mut u32) -> i32;
    }
    #[cfg(target_os = "macos")]
    let (level, option, mut data) = (0, 2, [0i32; 1]); // SOL_LOCAL, LOCAL_PEERPID
    #[cfg(target_os = "linux")]
    let (level, option, mut data) = (1, 17, [0i32; 3]); // SOL_SOCKET, SO_PEERCRED (pid, uid, gid)
    let mut len = size_of_val(&data) as u32;
    // SAFETY: a live socket and a writable, correctly sized buffer for the OS credential record.
    let rc = unsafe {
        getsockopt(
            socket.as_raw_fd(),
            level,
            option,
            data.as_mut_ptr(),
            &mut len,
        )
    };
    (rc == 0 && len == size_of_val(&data) as u32 && data[0] > 0).then_some(data[0] as u32)
}

fn healthy(pid: u32, interval: u64) -> Result<(), String> {
    // Bound connect and total read time as well as the runtime's per-read timeout.
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let result = runtime::checked_daemon(interval, |socket| peer_pid(socket) == Some(pid))
            .and_then(|s| s.map(|_| ()).ok_or_else(|| "No monitoring socket".into()));
        let _ = tx.send(result);
    });
    rx.recv_timeout(Duration::from_secs(3))
        .map_err(|_| "Monitoring socket timed out")?
}

pub(super) fn status() -> Result<String, String> {
    let manager = Manager::current()?;
    let pid = manager.pid(None)?;
    healthy(pid, config::load()?.interval)?;
    Ok(format!(
        "User service running (PID {pid}); fresh monitoring sample"
    ))
}

// Extract just the executable, then round-trip the *whole* definition, including data paths.
fn installed(text: &str, mac: bool) -> Result<PathBuf, String> {
    let mismatch =
        "Expected an unmodified `overtop service` definition with the current environment";
    let path = if mac {
        let (_, rest) = text
            .split_once("<key>ProgramArguments</key><array><string>")
            .ok_or(mismatch)?;
        rest.split_once("</string>")
            .ok_or(mismatch)?
            .0
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&amp;", "&")
    } else {
        text.lines()
            .find_map(|l| l.strip_prefix("ExecStart=\":")?.strip_suffix("\" daemon"))
            .ok_or(mismatch)?
            .replace("%%", "%")
    };
    let path = PathBuf::from(path);
    if !path.is_absolute()
        || path.file_name().is_none_or(|n| n != "overtop")
        || text.trim_end_matches('\n') != config::service_for(&path)?.trim_end_matches('\n')
    {
        return Err(mismatch.into());
    }
    Ok(path)
}

fn owned(path: &Path, uid: u32, directory: bool) -> Result<fs::Metadata, String> {
    let metadata = path
        .symlink_metadata()
        .map_err(|e| format!("Cannot inspect service files: {e}"))?;
    let expected_type = if directory {
        metadata.is_dir()
    } else {
        metadata.is_file()
    };
    if metadata.uid() != uid || metadata.mode() & 0o6022 != 0 || !expected_type {
        return Err(
            "Service files must be yours, not links, privileged or writable by others".into(),
        );
    }
    Ok(metadata)
}

fn unchanged(path: &Path, uid: u32, original: &fs::Metadata) -> Result<(), String> {
    let now = owned(path, uid, false)?;
    let version = |m: &fs::Metadata| (m.dev(), m.ino(), m.mtime(), m.mtime_nsec(), m.len());
    if version(&now) != version(original) {
        return Err("Service file changed during the operation; check it before retrying".into());
    }
    Ok(())
}

pub(super) fn change(upgrade: bool) -> Result<String, String> {
    let manager = Manager::current()?;
    let interval = config::load()?.interval;
    owned(
        manager.definition.parent().ok_or("No service directory")?,
        manager.uid,
        true,
    )?;
    owned(&manager.definition, manager.uid, false)?;
    let definition = File::open(&manager.definition).map_err(|e| e.to_string())?;
    definition
        .try_lock()
        .map_err(|_| "Another service operation may be in progress")?;
    let original = definition.metadata().map_err(|e| e.to_string())?;
    let mut text = String::new();
    (&definition)
        .take(65537)
        .read_to_string(&mut text)
        .map_err(|e| e.to_string())?;
    if text.len() > 65536 {
        return Err("Service definition exceeds 64 KiB".into());
    }
    let target = installed(&text, manager.mac)?;
    let prior = manager.pid(Some(&target))?;
    #[cfg(target_os = "linux")]
    let running = fs::read_link(format!("/proc/{prior}/exe")).ok();
    #[cfg(target_os = "macos")]
    let running = crate::macos::identity(prior)
        .filter(|(_, uid, ..)| *uid == manager.uid)
        .map(|(_, _, _, path, _)| PathBuf::from(path));
    if running.as_ref() != Some(&target) {
        return Err("Running service does not use the installed executable".into());
    }
    let source = upgrade
        .then(env::current_exe)
        .transpose()
        .map_err(|e| e.to_string())?;
    let mut previous = Some(prior);
    let pid = apply(source.as_deref(), &target, manager.uid, || {
        // launchd reopens the path; an editor may have replaced our locked inode.
        unchanged(&manager.definition, manager.uid, &original)?;
        let result = manager.restart(previous, interval, upgrade);
        if upgrade && result.is_err() {
            previous = manager.pid(None).ok();
        }
        result
    })?;
    Ok(format!(
        "User service restarted (PID {pid}); fresh monitoring sample"
    ))
}

fn stage(mut input: File, next: &Path) -> Result<(), String> {
    let mut file = File::options()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(next)
        .map_err(|e| format!("Cannot create overtop.next: {e}"))?;
    let result = (|| {
        let bytes = io::copy(&mut input, &mut file).map_err(|e| e.to_string())?;
        if bytes != input.metadata().map_err(|e| e.to_string())?.len() {
            return Err("Incomplete staged executable".into());
        }
        file.set_permissions(fs::Permissions::from_mode(0o700))
            .and_then(|_| file.sync_all())
            .map_err(|e| e.to_string())?;
        drop(file); // Executing a file still open for writing fails on Linux.
        let output = command::output(Command::new(next).arg("service"), 5000, 65536)
            .map_err(|_| "Staged executable failed validation")?;
        if output != format!("{}\n", config::service_for(next)?).as_bytes() {
            return Err("Staged executable produced an unexpected service definition".into());
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(next);
    }
    result
}

fn apply(
    source: Option<&Path>,
    target: &Path,
    uid: u32,
    mut restart: impl FnMut() -> Result<u32, String>,
) -> Result<u32, String> {
    owned(
        target.parent().ok_or("No installation directory")?,
        uid,
        true,
    )?;
    let old = owned(target, uid, false)?;
    if old.mode() & 0o100 == 0 {
        return Err("Installed binary is not executable".into());
    }
    let Some(source) = source else {
        return restart();
    };
    let input = File::open(source).map_err(|e| e.to_string())?;
    let new = input.metadata().map_err(|e| e.to_string())?;
    if !new.is_file() || new.len() > 256 * 1024 * 1024 {
        return Err("Expected a regular build (max 256 MiB)".into());
    }
    if (old.dev(), old.ino()) == (new.dev(), new.ino()) {
        return Err("Run `service upgrade` from the new build, not the installed binary".into());
    }
    let next = target.with_file_name("overtop.next");
    let backup = target.with_file_name("overtop.previous");
    stage(input, &next)?;
    if let Err(e) = unchanged(target, uid, &old) {
        let _ = fs::remove_file(next);
        return Err(e);
    }
    if let Err(e) = fs::hard_link(target, &backup) {
        let _ = fs::remove_file(next);
        return Err(format!("Cannot preserve overtop.previous: {e}"));
    }
    if let Err(e) = fs::rename(&next, target) {
        let _ = fs::remove_file(next);
        let _ = fs::remove_file(backup);
        return Err(format!("Cannot replace installed executable: {e}"));
    }
    match restart() {
        Ok(pid) => {
            fs::remove_file(backup)
                .map_err(|e| format!("Upgrade healthy but cannot remove overtop.previous: {e}"))?;
            Ok(pid)
        }
        Err(error) => {
            fs::rename(backup, target).map_err(|e| {
                format!("{error}; rollback failed: {e}; restore overtop.previous manually")
            })?;
            match restart() {
                Ok(_) => Err(format!("{error}; previous executable restored and running")),
                Err(e) => Err(format!(
                    "{error}; previous executable restored but restart unconfirmed: {e}"
                )),
            }
        }
    }
}
