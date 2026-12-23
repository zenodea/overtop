use std::collections::BTreeMap;

#[derive(Debug)]
pub(super) struct Query<'a> {
    pub command: String,
    pub json: bool,
    pub at: Option<i64>,
    pub range: Option<(i64, i64)>,
    pub limit: usize,
    pub pid: u32,
    pub start: Option<i64>,
    pub query: &'a str,
    pub sort: &'a str,
    pub event_kind: Option<&'a str>,
    pub severity: &'a str,
    pub category: Option<&'a str>,
    pub section: &'a str,
}

fn epoch(s: &str) -> Result<i64, String> {
    s.parse()
        .ok()
        .filter(|n| *n >= 0)
        .ok_or_else(|| "expected non-negative Unix seconds".into())
}

fn since(s: &str, until: i64) -> Result<i64, String> {
    for (suffix, scale) in [('s', 1), ('m', 60), ('h', 3600), ('d', 86400)] {
        if let Some(n) = s.strip_suffix(suffix) {
            let seconds = n
                .parse::<i64>()
                .ok()
                .filter(|n| *n > 0)
                .and_then(|n| n.checked_mul(scale))
                .ok_or("expected a positive duration such as --since 24h")?;
            return Ok((until - seconds).max(0));
        }
    }
    let start = epoch(s)?;
    if start > until {
        return Err("--since cannot be later than the end of the range".into());
    }
    Ok(start)
}

impl<'a> Query<'a> {
    pub fn parse(args: &'a [String], now: i64) -> Result<Self, String> {
        let mut words = vec![];
        let mut options = BTreeMap::new();
        let mut args = args.iter().map(String::as_str);
        while let Some(arg) = args.next() {
            if !arg.starts_with('-') || arg == "-h" || arg == "--help" {
                words.push(arg);
                continue;
            }
            let value = match arg {
                "--json" | "--security" | "--privacy" | "--new-apps" | "--network" => "",
                "--pid" | "--limit" | "--query" | "--sort" | "--kind" | "--category"
                | "--severity" | "--at" | "--since" | "--start" => args
                    .next()
                    .filter(|s| !s.is_empty() && !s.starts_with("--"))
                    .ok_or_else(|| format!("missing value for {arg}"))?,
                _ => return Err(format!("unknown option: {arg}")),
            };
            if options.insert(arg, value).is_some() {
                return Err(format!("duplicate option: {arg}"));
            }
        }
        let command = match words.as_slice() {
            ["privacy"] => "privacy active".into(),
            ["network"] => "network connections".into(),
            ["--help" | "-h"] => "help".into(),
            _ => words.join(" "),
        };
        let cmd = command.as_str();
        let get = |key| options.get(key).copied();
        let category = get("--category");
        let category_kind = match category {
            Some("monitoring") => Some("monitoring"),
            Some("security" | "privacy" | "performance") => Some("detection"),
            None => None,
            _ => {
                return Err(
                    "--category must be performance, privacy, security or monitoring".into(),
                );
            }
        };
        let event_kind = match cmd {
            "history" => Some(get("--kind").or(category_kind).unwrap_or("")),
            "tree" => Some("process"),
            "privacy history" => Some("privacy"),
            "network history" => Some("network"),
            "detections" => Some(category_kind.unwrap_or("detection")),
            "system logs" => Some("log"),
            _ => None,
        };
        let allowed = match cmd {
            "help" | "config" | "service" | "service status" => "",
            "status" | "doctor" => "--at",
            "report" => "--since --at --security --privacy --new-apps --network",
            "hardware" => "--at --since --limit",
            "inspect" => "--at --pid --since --limit",
            "tree" => "--at --pid --start --since --limit",
            "processes" => "--at --sort --query --limit",
            "network bandwidth" | "network destinations" => "--at --since --query --limit",
            "apps" => "--at --since --query --limit",
            "privacy active" | "network connections" | "network listeners" | "system" => {
                "--at --query --limit"
            }
            "history" => "--at --since --limit --query --kind --severity --category",
            "detections" => "--at --since --limit --query --severity --category",
            _ if event_kind.is_some() => "--at --since --limit --query --severity",
            _ => return Err(format!("unknown command: {cmd}; try overtop --help")),
        };
        for &key in options.keys() {
            if key != "--json" && !allowed.split_whitespace().any(|s| s == key) {
                return Err(format!("{key} is not supported by {cmd}"));
            }
        }
        let at = get("--at").map(epoch).transpose()?;
        let until = at.unwrap_or(now);
        let range = match get("--since") {
            Some(s) => Some((since(s, until)?, until)),
            None if cmd == "report" => Some(((until - 7 * 86400).max(0), until)),
            None if cmd == "network destinations" => Some(((until - 86_400).max(0), until)),
            None if cmd == "apps" || event_kind.is_some() => Some((0, until)),
            None => None,
        };
        if matches!(cmd, "inspect" | "hardware") && range.is_none() && get("--limit").is_some() {
            return Err(format!("{cmd} --limit requires --since"));
        }
        let max = if range.is_some()
            && matches!(cmd, "hardware" | "inspect" | "network bandwidth" | "apps")
        {
            100
        } else {
            1000
        };
        let limit = get("--limit")
            .unwrap_or("100")
            .parse()
            .ok()
            .filter(|n| (1..=max).contains(n))
            .ok_or_else(|| format!("--limit must be 1..{max}"))?;
        let start = get("--start").map(epoch).transpose()?;
        if start.is_some_and(|s| s == 0 || s > until) {
            return Err("--start must be positive and no later than the range end".into());
        }
        let pid = if matches!(cmd, "inspect" | "tree") {
            get("--pid")
                .and_then(|s| s.parse().ok())
                .filter(|n| *n > 0)
                .ok_or_else(|| format!("{cmd} requires --pid with a positive process ID"))?
        } else {
            0
        };
        let sort = get("--sort").unwrap_or("cpu");
        if !matches!(
            sort,
            "cpu" | "ram" | "gpu" | "pid" | "upload" | "download" | "read" | "write"
        ) {
            return Err("unknown --sort; see overtop --help".into());
        }
        if !matches!(
            event_kind,
            None | Some(
                "" | "privacy"
                    | "network"
                    | "process"
                    | "system"
                    | "log"
                    | "detection"
                    | "monitoring"
                    | "action"
            )
        ) {
            return Err("unknown event --kind; see overtop --help".into());
        }
        let severity = get("--severity").unwrap_or("");
        if !matches!(severity, "" | "info" | "notice" | "warning" | "critical") {
            return Err("--severity must be info, notice, warning or critical".into());
        }
        let mut sections = ["--security", "--privacy", "--new-apps", "--network"]
            .into_iter()
            .filter(|s| options.contains_key(s));
        let section = sections.next().unwrap_or("").trim_start_matches('-');
        if sections.next().is_some() {
            return Err("select at most one report section".into());
        }
        Ok(Self {
            section,
            command,
            json: get("--json").is_some(),
            at,
            range,
            limit,
            pid,
            start,
            query: get("--query").unwrap_or(""),
            sort,
            event_kind,
            severity,
            category,
        })
    }
}
