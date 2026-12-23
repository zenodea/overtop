//! Shared, local-only settings and per-user service templates.
use crate::model::Settings;
use std::{
    collections::HashSet,
    env, fs,
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

const MAX_BYTES: usize = 64 * 1024;

fn overtop_home() -> Option<PathBuf> {
    env::var_os("OVERTOP_HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
}

fn directory(state: bool) -> PathBuf {
    if let Some(path) = overtop_home() {
        return path;
    }
    // Don't put private history in the working directory if HOME lookup fails.
    let home = env::home_dir()
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| "/dev/null".into());
    if cfg!(target_os = "macos") {
        return home.join("Library/Application Support/Overtop");
    }
    let (var, fallback) = if state {
        ("XDG_STATE_HOME", ".local/state")
    } else {
        ("XDG_CONFIG_HOME", ".config")
    };
    env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home.join(fallback))
        .join("overtop")
}

pub fn db_path() -> PathBuf {
    directory(true).join("history.sqlite3")
}

pub fn config_path() -> PathBuf {
    directory(false).join("config.conf")
}

/// Optional colours for the dashboard, followed while it runs.
pub fn theme_path() -> PathBuf {
    directory(false).join("theme.json")
}

pub fn template(cfg: &Settings) -> String {
    let Settings {
        interval,
        budget_gib,
        retention_days,
        privacy,
        network,
        detailed,
        system_logs,
        watch_paths,
        detections,
        notifications,
        cpu_threshold,
        upload_mib,
        threat_list,
        color,
    } = cfg;
    let mut text = format!(
        "# Overtop — seconds, GiB and days\n\
        interval={interval}\nbudget_gib={budget_gib}\nretention_days={retention_days}\n\n\
        privacy={privacy}\nnetwork={network}\ndetailed={detailed}\nsystem_logs={system_logs}\n\
        detections={detections}\nnotifications={notifications}\ncpu_threshold={cpu_threshold}\n\
        upload_mib={upload_mib}\nthreat_list={threat_list}\ncolor={color}\n\n\
        # Repeat to opt in to metadata checks for individual paths.\n# watch_path=/absolute/path\n"
    );
    for path in watch_paths {
        text.push_str(&format!("watch_path={path}\n"));
    }
    text
}

fn validate(cfg: &Settings) -> Result<(), String> {
    for (name, value, max) in [
        ("interval", cfg.interval, 60),
        ("budget_gib", cfg.budget_gib, 1024),
        ("retention_days", cfg.retention_days, 3650),
        ("cpu_threshold", cfg.cpu_threshold, 100),
        ("upload_mib", cfg.upload_mib, 1048576),
    ] {
        if !(1..=max).contains(&value) {
            return Err(format!("{name} must be in 1..={max}"));
        }
    }
    let valid_path =
        |p: &str| Path::new(p).is_absolute() && p.trim() == p && !p.contains(char::is_control);
    if !cfg.threat_list.is_empty() && !valid_path(&cfg.threat_list) {
        return Err("threat_list must be empty or an absolute path".into());
    }
    let mut seen = HashSet::new();
    if cfg.watch_paths.len() > 128
        || cfg
            .watch_paths
            .iter()
            .any(|p| !valid_path(p) || !seen.insert(p))
    {
        return Err("watch_path requires distinct absolute paths (maximum 128)".into());
    }
    Ok(())
}

fn parse(text: &str) -> Result<Settings, String> {
    if text.len() > MAX_BYTES {
        return Err("configuration exceeds 64 KiB".into());
    }
    let mut cfg = Settings::default();
    let mut seen = HashSet::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let error = |msg: &str| format!("line {}: {msg}", i + 1);
        let (key, value) = line
            .split_once('=')
            .ok_or_else(|| error("expected key=value"))?;
        let (key, value) = (key.trim(), value.trim());
        if key != "watch_path" && !seen.insert(key) {
            return Err(error("duplicate key"));
        }
        let flag = || value.parse().map_err(|_| error("expected true or false"));
        let number = || {
            value
                .parse()
                .map_err(|_| error("expected an unsigned integer"))
        };
        match key {
            "interval" => cfg.interval = number()?,
            "budget_gib" => cfg.budget_gib = number()?,
            "retention_days" => cfg.retention_days = number()?,
            "privacy" => cfg.privacy = flag()?,
            "network" => cfg.network = flag()?,
            "detailed" => cfg.detailed = flag()?,
            "system_logs" => cfg.system_logs = flag()?,
            "watch_path" => cfg.watch_paths.push(value.into()),
            "detections" => cfg.detections = flag()?,
            "notifications" => cfg.notifications = flag()?,
            "cpu_threshold" => cfg.cpu_threshold = number()?,
            "upload_mib" => cfg.upload_mib = number()?,
            "threat_list" => cfg.threat_list = value.into(),
            "color" => cfg.color = flag()?,
            _ => return Err(error("unknown key")),
        }
    }
    validate(&cfg)?;
    Ok(cfg)
}

pub fn load() -> Result<Settings, String> {
    let path = config_path();
    let error = |e: io::Error| format!("{}: {e}", path.display());
    let file = match fs::File::open(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Settings::default()),
        result => result.map_err(error)?,
    };
    let mut text = String::new();
    file.take(MAX_BYTES as u64 + 1)
        .read_to_string(&mut text)
        .map_err(error)?;
    parse(&text).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn save(cfg: &Settings) -> Result<(), String> {
    validate(cfg)?;
    let text = template(cfg);
    if text.len() > MAX_BYTES {
        return Err("configuration exceeds 64 KiB".into());
    }
    let path = config_path();
    replace(&path, &text).map_err(|e| format!("{}: {e}", path.display()))
}

fn replace(path: &Path, text: &str) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path.parent().unwrap())?;
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    let result = file
        .write_all(text.as_bytes())
        .and_then(|_| file.sync_all())
        .and_then(|_| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

fn service_path(path: &Path) -> Result<&str, String> {
    path.to_str()
        .filter(|s| !s.contains(char::is_control))
        .ok_or_else(|| "service paths require UTF-8 without control characters".into())
}

pub fn service() -> Result<String, String> {
    let exe = env::current_exe().map_err(|e| e.to_string())?;
    service_for(&exe)
}

pub(crate) fn service_for(exe: &Path) -> Result<String, String> {
    let mut vars = Vec::new();
    if let Some(path) = overtop_home() {
        vars.push((
            "OVERTOP_HOME",
            std::path::absolute(path).map_err(|e| e.to_string())?,
        ));
    } else if !cfg!(target_os = "macos") {
        for key in ["XDG_CONFIG_HOME", "XDG_STATE_HOME"] {
            if let Some(path) = env::var_os(key)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
            {
                vars.push((key, path));
            }
        }
    }
    render_service(service_path(exe)?, &vars, cfg!(target_os = "macos"))
}

fn render_service(exe: &str, vars: &[(&str, PathBuf)], mac: bool) -> Result<String, String> {
    let mut environment = String::new();
    if mac {
        let xml = |s: &str| {
            s.replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
        };
        for (key, path) in vars {
            environment.push_str(&format!(
                "<key>{key}</key><string>{}</string>",
                xml(service_path(path)?)
            ));
        }
        return Ok(format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>local.overtop</string>
  <key>ProgramArguments</key><array><string>{}</string><string>daemon</string></array>
  <key>EnvironmentVariables</key><dict>{environment}</dict>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>Umask</key><integer>63</integer>
</dict></plist>
"#,
            xml(exe)
        ));
    }
    if exe.contains(['\'', '"', '\\']) {
        return Err("systemd does not allow quotes or backslashes in executable paths".into());
    }
    // systemd expands % specifiers even in quotes. The ':' prefix disables $ expansion.
    let quote = |s: &str| {
        s.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%")
    };
    for (key, path) in vars {
        environment.push_str(&format!(
            "Environment=\"{key}={}\"\n",
            quote(service_path(path)?)
        ));
    }
    Ok(format!(
        r#"[Unit]
Description=Overtop local monitor

[Service]
Type=exec
{environment}ExecStart=":{}" daemon
UMask=0077
Restart=on-failure
RestartSec=5

[Install]
WantedBy=default.target
"#,
        quote(exe)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn opt_in_and_round_trip() {
        let cfg = parse("# local\n interval = 60\nwatch_path=/a b=c#d\nwatch_path=/e\n").unwrap();
        assert_eq!(cfg.interval, 60);
        assert!(!cfg.detailed && !cfg.system_logs && !cfg.notifications);
        assert_eq!(cfg.watch_paths, ["/a b=c#d", "/e"]);
        let text = template(&cfg);
        assert_eq!(template(&parse(&text).unwrap()), text);
    }

    #[test]
    fn strict_settings() {
        for input in [
            "wat=true",
            "interval 2",
            "interval=0",
            "interval=61",
            "budget_gib=1025",
            "budget_gib=0",
            "retention_days=0",
            "cpu_threshold=101",
            "upload_mib=-1",
            "privacy=on",
            "color=true\ncolor=false",
            "watch_path=relative",
            "watch_path=/a\nwatch_path=/a",
            "threat_list=~/list",
        ] {
            assert!(parse(input).is_err(), "{input}");
        }
        let cfg = Settings {
            watch_paths: vec!["/a\nnotifications=true".into()],
            ..Settings::default()
        };
        assert!(validate(&cfg).is_err());
    }

    #[test]
    fn private_replacement() {
        let dir = env::temp_dir().join(format!("overtop-config-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("app/config.conf");
        replace(&path, "privacy=false").unwrap();
        let mut old = fs::File::open(&path).unwrap();
        replace(&path, "privacy=true").unwrap();
        let mut original = String::new();
        old.read_to_string(&mut original).unwrap();
        assert_eq!(original, "privacy=false");
        assert_eq!(fs::read_to_string(&path).unwrap(), "privacy=true");
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(dir.join("app")).unwrap().permissions().mode() & 0o777,
            0o700
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn escape_service_paths() {
        let vars = [("OVERTOP_HOME", PathBuf::from("/a&b/100%"))];
        let unit = render_service("/a b/100%", &vars, false).unwrap();
        assert!(unit.contains("ExecStart=\":/a b/100%%\" daemon"));
        assert!(unit.contains("Environment=\"OVERTOP_HOME=/a&b/100%%\""));
        assert!(render_service("/x'y", &vars, false).is_err());
        let plist = render_service("/a<b", &vars, true).unwrap();
        assert!(plist.contains("<string>/a&lt;b</string><string>daemon</string>"));
        assert!(plist.contains("<string>/a&amp;b/100%</string>"));
    }
}
