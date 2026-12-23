//! Read-only queries and explicit, separate user service operations.
mod apps;
mod args;
mod human;
mod report;
mod service;
#[cfg(test)]
mod tests;
mod tree;

use crate::{
    codec::{Value, quote},
    config,
    model::*,
    runtime,
    store::Store,
};
use args::Query;
use human::clean;

pub const HELP: &str = "Overtop — local monitoring
Usage: overtop [COMMAND] [OPTIONS] [--json]

  (no command)               Interactive dashboard
  daemon                     Record history in the foreground
  report [--security|--privacy|--new-apps|--network]  Summarize retained events (default 7d)
  status | doctor            Observation summary | collector coverage and limitations
  hardware                   CPU, memory, disk, GPU and sensors
  apps                       Recorded app identities, SHA-256 changes, privacy and peers
  processes [--sort FIELD]   cpu (default), ram, gpu, pid, upload, download, read, write
  inspect --pid N            One process (check start time for PID reuse)
  tree --pid N [--start EPOCH]  Recorded ancestors and descendants (PID + start)
  privacy [active|history]   Open/streaming access or privacy events
  network [connections|listeners|bandwidth|history]
  network destinations       Observed peers and byte deltas by app (default: last 24h)
  system [logs]              System metrics or recorded log events
  history [--kind KIND]      privacy, network, process, system, log, detection, monitoring, action
  detections                 Recorded detection events
  config | service           Print configuration or user service definition; do not install
  service status             Check the user service and its live sample
  service restart            Restart an existing generated user service
  service upgrade            Replace its installed binary with this build; restart or roll back

  --at EPOCH                 Latest stored sample at/before Unix seconds; range end for history
  --since 24h|EPOCH          Range start (s, m, h, d or Unix seconds). Also selects sample
                             history for hardware, network bandwidth and inspect
  --category NAME            Findings in history/detections: performance, privacy, security, monitoring
  --severity LEVEL           Exact event level: info, notice, warning or critical
  --query TEXT               Substring filter for lists and events
  --limit N                  Newest N events/samples or first N rows (1–1000, default 100;
                             sample histories max 100)
  --json                     One JSON object, schema version 1 (queries only)
  -h, --help                 Show this help";

pub fn error(message: &str) -> String {
    format!(
        r#"{{"schema_version":1,"ok":false,"error":{}}}"#,
        quote(message)
    )
}

pub fn run(args: &[String]) -> Result<String, String> {
    if let [cmd, action] = args
        && cmd == "service"
        && matches!(action.as_str(), "restart" | "upgrade")
    {
        return service::change(action == "upgrade").map_err(|e| clean(&e));
    }
    Query::parse(args, now())
        .and_then(|q| q.execute())
        .map_err(|e| clean(&e))
}

impl Query<'_> {
    fn execute(&self) -> Result<String, String> {
        let text = match self.command.as_str() {
            "config" => Some(config::template(&config::load()?)),
            "service" => Some(config::service()?),
            "service status" => Some(service::status()?),
            "help" => Some(HELP.into()),
            _ => None,
        };
        if let Some(text) = text {
            // Never silently change a path in a file the caller may redirect to disk.
            let data = if self.json {
                text.json()
            } else if text.split('\n').any(|line| clean(line) != line) {
                return Err(
                    "unsafe terminal characters in template; request --json instead".into(),
                );
            } else {
                text
            };
            return Ok(self.output(None, &[], data));
        }
        if let Some((since, until)) = self.range {
            let store = Store::open(&config::db_path(), false)?;
            if self.command == "report" {
                let data = report::run(&store, since, until, self.section, self.json)?;
                return Ok(self.output(None, &[], data));
            }
            let data = if self.command == "tree" {
                tree::render(&store, since, until, self)?
            } else if self.command == "network destinations" {
                let peers = store.destinations(since, until, self.query, self.limit)?;
                self.rows(peers, human::DESTINATIONS, human::destination)
            } else if self.command == "apps" {
                self.apps(&store, since, until)?
            } else if let Some(kind) = self.event_kind {
                let events = store.filtered_events(
                    (since, until),
                    kind,
                    self.query,
                    self.severity,
                    self.category,
                    self.limit,
                )?;
                self.rows(events, "TIME       LEVEL    KIND       CATEGORY     ACTION           PID APP  RESOURCE  TITLE  DETAIL", human::event)
            } else {
                self.series(store.series(since, until, self.limit)?)
            };
            return Ok(self.output(None, &[], data));
        }
        let snapshot = if let Some(at) = self.at {
            Store::open(&config::db_path(), false)?
                .snapshot(at)?
                .ok_or_else(|| format!("no stored sample at or before {at}"))?
        } else {
            runtime::live()?
        };
        self.snapshot(snapshot)
    }

    fn output(&self, at: Option<i64>, sources: &[Source], data: String) -> String {
        if self.json {
            let sources = sources
                .iter()
                .map(Value::json)
                .collect::<Vec<_>>()
                .join(",");
            return format!(
                r#"{{"schema_version":1,"ok":true,"command":{},"at":{},"sources":[{}],"data":{}}}"#,
                self.command.json(),
                at.json(),
                sources,
                data
            );
        }
        let Some(at) = at else { return data };
        if self.command == "doctor" {
            return format!("Sample {at}\n{data}");
        }
        let ok = sources.iter().filter(|s| s.state == "ok").count();
        format!(
            "Sample {at} · {ok}/{} sources fully available · see doctor for details\n{data}",
            sources.len()
        )
    }

    fn rows<T: Value>(&self, mut rows: Vec<T>, header: &str, row: fn(&T) -> String) -> String {
        // For series, --limit counts samples (not interfaces within each sample).
        rows.truncate(
            if self.range.is_some() && self.command == "network bandwidth" {
                1000
            } else {
                self.limit
            },
        );
        if self.json {
            rows.json()
        } else if rows.is_empty() {
            "No matching observations.".into()
        } else {
            format!(
                "{header}\n{}",
                rows.iter().map(row).collect::<Vec<_>>().join("\n")
            )
        }
    }

    fn snapshot(&self, mut s: Snapshot) -> Result<String, String> {
        let needle = self.query.to_lowercase();
        let matches = |fields: &[&str]| {
            needle.is_empty() || fields.iter().any(|f| f.to_lowercase().contains(&needle))
        };
        let pid_matches = |pid: Option<u32>| {
            !needle.is_empty() && pid.is_some_and(|p| p.to_string().contains(&needle))
        };
        let data = match self.command.as_str() {
            "status" => {
                let processes = s.processes.len();
                let sockets = s.connections.len();
                let streams = s.access.iter().filter(|a| a.status == "streaming").count();
                let handles = s.access.iter().filter(|a| a.status == "open").count();
                if self.json {
                    format!(
                        r#"{{"processes":{processes},"connections":{sockets},"streams":{streams},"open_handles":{handles}}}"#
                    )
                } else {
                    let history = s
                        .sources
                        .iter()
                        .find(|s| s.name == "History")
                        .map(|s| format!("\n{}", human::source(s)))
                        .unwrap_or_default();
                    format!(
                        "{processes} processes · {sockets} sockets · {streams} streams · {handles} open device handles (not proof of recording){history}"
                    )
                }
            }
            "doctor" => self.rows(
                s.sources.clone(),
                "SOURCE                   STATE        DETAIL",
                human::source,
            ),
            "hardware" => {
                if self.json {
                    s.hardware.json()
                } else {
                    human::hardware(&s.hardware)
                }
            }
            "inspect" => {
                let p = s
                    .process(self.pid)
                    .ok_or_else(|| format!("PID {} not observed at {}", self.pid, s.at))?;
                if self.json {
                    p.json()
                } else {
                    human::inspect(p)
                }
            }
            "processes" => {
                s.processes
                    .retain(|p| matches(&[&p.name, &p.exe, &p.user]) || pid_matches(Some(p.pid)));
                s.processes.sort_unstable_by(|a, b| {
                    match self.sort {
                        "cpu" => percent(b.cpu).total_cmp(&percent(a.cpu)),
                        "gpu" => percent(b.gpu).total_cmp(&percent(a.gpu)),
                        "ram" => b.ram.cmp(&a.ram),
                        "upload" => b.tx_bps.cmp(&a.tx_bps),
                        "download" => b.rx_bps.cmp(&a.rx_bps),
                        "read" => b.read_bps.cmp(&a.read_bps),
                        "write" => b.write_bps.cmp(&a.write_bps),
                        _ => a.pid.cmp(&b.pid),
                    }
                    .then(a.pid.cmp(&b.pid))
                });
                self.rows(s.processes, human::PROCESS, human::process)
            }
            "privacy active" => {
                s.access.retain(|a| {
                    is_active(a)
                        && (matches(&[
                            &a.resource,
                            &a.status,
                            &a.app,
                            &a.device,
                            &a.source,
                            &a.permission,
                        ]) || pid_matches(a.pid))
                });
                self.rows(s.access, "RESOURCE      STATUS         PID APP             SINCE  SOURCE  DEVICE  PERMISSION", human::access)
            }
            "network connections" | "network listeners" => {
                s.connections.retain(|c| {
                    (self.command == "network connections"
                        || matches!(c.state.as_str(), "LISTEN" | "UNCONN"))
                        && (matches(&[&c.protocol, &c.state, &c.local, &c.remote, &c.app])
                            || pid_matches(c.pid))
                });
                self.rows(s.connections, "NET STATE            PID APP                 DOWN/s       UP/s  LOCAL  REMOTE  SINCE", human::connection)
            }
            "network bandwidth" => self.bandwidth(s.interfaces),
            "system" => {
                s.system.retain(|m| matches(&[&m.name, &m.value]));
                self.rows(s.system, "SYSTEM", human::metric)
            }
            _ => unreachable!(),
        };
        Ok(self.output(Some(s.at), &s.sources, data))
    }

    fn bandwidth(&self, mut interfaces: Vec<Interface>) -> String {
        let needle = self.query.to_lowercase();
        interfaces.retain(|i| i.name.to_lowercase().contains(&needle));
        self.rows(interfaces, human::BANDWIDTH, human::interface)
    }

    fn series(&self, samples: Vec<Snapshot>) -> String {
        let mut rows = Vec::new();
        for s in samples {
            let (key, data) = match self.command.as_str() {
                "inspect" => {
                    let p = s.process(self.pid);
                    (
                        "process",
                        if self.json {
                            p.map_or_else(|| "null".into(), Value::json)
                        } else {
                            p.map_or_else(|| "Not observed".into(), human::inspect)
                        },
                    )
                }
                "hardware" => (
                    "hardware",
                    if self.json {
                        s.hardware.json()
                    } else {
                        human::hardware(&s.hardware)
                    },
                ),
                "network bandwidth" => ("interfaces", self.bandwidth(s.interfaces)),
                _ => unreachable!(),
            };
            rows.push(if self.json {
                format!(r#"{{"at":{},"{key}":{data}}}"#, s.at)
            } else {
                format!("Sample {}\n{data}", s.at)
            });
        }
        if self.json {
            format!("[{}]", rows.join(","))
        } else if rows.is_empty() {
            "No stored samples.".into()
        } else {
            rows.join("\n\n")
        }
    }
}

fn percent(value: Option<f64>) -> f64 {
    value.filter(|p| p.is_finite()).unwrap_or(f64::NEG_INFINITY)
}

fn is_active(a: &Access) -> bool {
    matches!(a.status.as_str(), "streaming" | "open")
}
