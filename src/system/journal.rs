//! Only request structured journal metadata. Never ingest MESSAGE, CMDLINE or environment.
use crate::{command::output, model::*};
use std::process::Command;

#[derive(Default)]
pub(super) struct Journal {
    last: Option<i64>,
    error: Option<String>,
}

impl Journal {
    pub(super) fn sample(&mut self, s: &mut Snapshot, enabled: bool, events: &mut Vec<Event>) {
        if !enabled {
            *self = Self::default();
            s.source("Journal", "disabled", "Opt in with system_logs");
            return;
        }
        let until = s.at;
        let last = *self.last.get_or_insert(until);
        if until < last {
            self.last = Some(until);
        } else if until - last >= 10 {
            let since = last.max(until - 60);
            self.last = Some(until);
            let mut cmd = Command::new("journalctl");
            cmd.args(["--no-pager", "--quiet", "--boot", "--priority=warning", "--lines=32", "--output=export"])
                .arg("--output-fields=PRIORITY,_PID,_TRANSPORT,MESSAGE_ID,UNIT,USER_UNIT,_SYSTEMD_UNIT,_SYSTEMD_USER_UNIT")
                .arg(format!("--since=@{since}"))
                .arg(format!("--until=@{until}"));
            let result = output(&mut cmd, 400, 65536);
            self.error = result
                .and_then(|data| parse(&data, since, until))
                .map(|batch| events.extend(batch))
                .err();
        }
        if let Some(error) = &self.error {
            s.source("Journal", "unavailable", error.clone());
        } else {
            s.source("Journal", "partial", "Accessible warnings and errors since opt-in; metadata only. Up to 32 entries per 10–60s poll; OOM/failure labels require systemd IDs");
        }
    }
}

fn parse(data: &[u8], since: i64, until: i64) -> Result<Vec<Event>, String> {
    const INVALID: &str = "Unsupported binary or malformed journal metadata";
    // Export encodes binary values as a field name without '=' followed by raw
    // length and data. Reject such a batch rather than parsing bytes as records.
    let text = std::str::from_utf8(data).map_err(|_| INVALID)?;
    let mut events = vec![];
    for record in text.split("\n\n").filter(|r| !r.is_empty()) {
        let fields: Vec<_> = record
            .lines()
            .map(|line| line.split_once('=').ok_or(INVALID))
            .collect::<Result<_, _>>()?;
        let field = |key| {
            fields
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| *value)
                .unwrap_or("")
        };
        let at = field("__REALTIME_TIMESTAMP")
            .parse::<i64>()
            .map_err(|_| INVALID)?
            / 1_000_000;
        // journalctl includes the upper bound. Save that second for the next poll.
        if !(since..until).contains(&at) {
            continue;
        }
        let severity = match field("PRIORITY") {
            "0" | "1" | "2" => "critical",
            "3" => "error",
            "4" => "warning",
            _ => continue,
        };
        // IDs from systemd/sd-messages.h; no text searches in user messages.
        let (action, title) = match field("MESSAGE_ID") {
            "d989611b15e44c9dbf31e3c81256e4ed" | "fe6faa94e7774663a0da52717891d8ef" => {
                ("oom", "Out-of-memory kill")
            }
            "be02cf6855d2428ba40df7e9d022f03d" => ("failed", "Unit start failed"),
            "d9b373ed55a64feb8242e02dbe79a49c" => ("failed", "Unit failed"),
            "fc2e22bc6ee647b6b90729ab34a250b1" => ("crash", "Process core dump"),
            _ => (
                severity,
                match severity {
                    "warning" => "Journal warning",
                    "error" => "Journal error",
                    _ => "Critical journal entry",
                },
            ),
        };
        let mut e = Event::new(at, "log", action, title);
        e.resource = "Journal".into();
        e.level = if severity == "critical" || action == "oom" {
            "critical"
        } else {
            "warning"
        }
        .into();
        let transport = match field("_TRANSPORT") {
            t @ ("journal" | "kernel" | "stdout" | "audit" | "syslog" | "driver") => t,
            _ => "unknown",
        };
        e.detail = format!("{severity} · {transport}");
        if let Some(unit) = ["USER_UNIT", "UNIT", "_SYSTEMD_USER_UNIT", "_SYSTEMD_UNIT"]
            .iter()
            .find_map(|key| service(field(key)))
        {
            e.detail.push_str(&format!(" · {unit}"));
        }
        // The sender (often PID 1) need not be the process that failed.
        if let Ok(pid) = field("_PID").parse::<u32>() {
            e.detail.push_str(&format!(" · sender PID {pid}"));
        }
        events.push(e);
    }
    Ok(events)
}

fn service(unit: &str) -> Option<String> {
    let name = unit.strip_suffix(".service")?;
    let (base, instance) = name
        .split_once('@')
        .map_or((name, ""), |(base, _)| (base, "@…"));
    if base.is_empty()
        || base.len() > 80
        || !base
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    {
        return None;
    }
    Some(format!("{base}{instance}.service"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn journal_windows_classify_ids_and_discard_untrusted_text() {
        let data = b"__REALTIME_TIMESTAMP=10000101\nPRIORITY=3\n_PID=1\n_TRANSPORT=journal\n\
            MESSAGE_ID=fe6faa94e7774663a0da52717891d8ef\nUNIT=sample@secret.service\nMESSAGE=test-secret\n\n\
            __REALTIME_TIMESTAMP=11999999\nPRIORITY=4\nMESSAGE_ID=d9b373ed55a64feb8242e02dbe79a49c\n\
            UNIT=untrusted secret.service\n\n\
            __REALTIME_TIMESTAMP=12000000\nPRIORITY=3\n_TRANSPORT=kernel\n\n";
        let batch = parse(data, 10, 12).unwrap();
        assert_eq!(batch.len(), 2);
        assert_eq!(batch[0].action, "oom");
        assert_eq!(batch[0].level, "critical");
        assert!(batch[0].detail.contains("sample@….service"));
        assert_eq!(batch[0].pid, None);
        assert_eq!(batch[1].action, "failed");
        assert!(!format!("{batch:?}").contains("secret"));
        let next = parse(data, 12, 15).unwrap();
        assert_eq!(next.len(), 1);
        assert_eq!(next[0].action, "error");
        assert!(parse(b"UNIT\n\x01\x00\x00", 10, 12).is_err());
    }
}
