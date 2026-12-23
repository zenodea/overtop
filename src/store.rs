//! Local private history. One writer publishes a sample and its events atomically;
//! WAL readers see either the previous commit or the complete new observation.
mod compression;
mod db;
mod destinations;
mod graphs;

pub(crate) use graphs::GraphBucket;

use crate::codec::Value;
use crate::model::{DestinationTick, Event, ProcessMeta, Settings, Snapshot};
use db::{Db, Param::*};
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::ErrorKind;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

const DAY: i64 = 86_400;

pub struct Store {
    db: Db,
    write: bool,
    last_sample: Option<i64>,
    page_size: u64,
    event_select: &'static str,
}

impl db::Statement<'_> {
    fn next_event(&mut self) -> Result<Option<Event>, String> {
        let Some(data) = self.next_blob()? else {
            return Ok(None);
        };
        let mut event = Event::decode(data).ok_or("invalid event record")?;
        if let Some(meta) = self.optional_blob(1)? {
            event.process = Some(ProcessMeta::decode(meta).ok_or("invalid process metadata")?);
        }
        Ok(Some(event))
    }
}

fn private_file(path: &Path, write: bool) -> std::io::Result<PathBuf> {
    let name = path.file_name().ok_or(ErrorKind::InvalidInput)?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if write {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)?;
    }
    // NOFOLLOW also rejects parent symlinks (e.g. /var on macOS). Resolve only
    // the enclosing directory, never a symlink at the database filename.
    let path = parent.canonicalize()?.join(name);
    if write {
        // Pre-create before SQLite can use its default (potentially public) mode.
        if let Err(e) = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            && e.kind() != ErrorKind::AlreadyExists
        {
            return Err(e);
        }
    }
    let meta = fs::symlink_metadata(&path)?;
    if !meta.is_file() || meta.permissions().mode() & 0o077 != 0 {
        return Err(std::io::Error::new(
            ErrorKind::PermissionDenied,
            "expected a private regular database file (mode 0600)",
        ));
    }
    Ok(path)
}

impl Store {
    pub fn open(path: &Path, write: bool) -> Result<Self, String> {
        let file = private_file(path, write).map_err(|e| format!("{}: {e}", path.display()))?;
        let db = Db::open(&file, write)?;
        for sql in [
            "PRAGMA busy_timeout=2000",
            "PRAGMA trusted_schema=OFF",
            "PRAGMA temp_store=MEMORY",
        ] {
            db.exec(sql, &[])?;
        }
        if write {
            db.exec("PRAGMA auto_vacuum=FULL", &[])?;
            if db.query("PRAGMA journal_mode=WAL", &[])?.next_blob()? != Some(b"wal") {
                return Err("SQLite WAL mode unavailable".into());
            }
            for sql in [
                "PRAGMA synchronous=NORMAL",
                "PRAGMA secure_delete=ON",
                "PRAGMA journal_size_limit=4194304",
                "CREATE TABLE IF NOT EXISTS snapshots(at INTEGER PRIMARY KEY, expires INTEGER NOT NULL, data BLOB NOT NULL)",
                "CREATE INDEX IF NOT EXISTS expiry ON snapshots(expires)",
                "CREATE TABLE IF NOT EXISTS graph_buckets(at INTEGER NOT NULL, span INTEGER NOT NULL, expires INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY(at,span)) WITHOUT ROWID",
                "CREATE INDEX IF NOT EXISTS graph_expiry ON graph_buckets(expires)",
                // Age, budget and explicit clears also work when using an older writer.
                "CREATE TRIGGER IF NOT EXISTS forget_graph AFTER DELETE ON snapshots BEGIN DELETE FROM graph_buckets WHERE at=OLD.at; END",
                "CREATE TABLE IF NOT EXISTS destination_samples(at INTEGER PRIMARY KEY, data BLOB NOT NULL)",
                "CREATE TABLE IF NOT EXISTS events(at INTEGER NOT NULL, kind TEXT NOT NULL, level TEXT NOT NULL, data BLOB NOT NULL)",
                "CREATE INDEX IF NOT EXISTS chronology ON events(at)",
                "CREATE INDEX IF NOT EXISTS category ON events(kind,at)",
            ] {
                db.exec(sql, &[])?;
            }
        }
        let has_meta =
            || db.number("SELECT 1 FROM pragma_table_info('events') WHERE name='process_meta'");
        if write && has_meta()?.is_none() {
            db.transaction(|| {
                if has_meta()?.is_none() {
                    db.exec("ALTER TABLE events ADD COLUMN process_meta BLOB", &[])?;
                }
                Ok(())
            })?;
        }
        let event_select = if write || has_meta()?.is_some() {
            "SELECT data,process_meta FROM events"
        } else {
            "SELECT data,NULL FROM events"
        };
        let last_sample = db.number("SELECT at FROM snapshots ORDER BY at DESC LIMIT 1")?;
        let page_size = db.number("PRAGMA page_size")?.ok_or("missing page size")? as u64;
        Ok(Self {
            db,
            write,
            last_sample,
            page_size,
            event_select,
        })
    }

    pub fn save(&mut self, s: &Snapshot, events: &[Event], cfg: &Settings) -> Result<(), String> {
        self.save_with_destinations(s, events, cfg, &DestinationTick::default())
    }

    pub(crate) fn save_with_destinations(
        &mut self,
        s: &Snapshot,
        events: &[Event],
        cfg: &Settings,
        tick: &DestinationTick,
    ) -> Result<(), String> {
        if !self.write {
            return Err("history is read-only".into());
        }
        let at = s.at;
        let sample = self
            .last_sample
            .is_none_or(|t| at < t || at.saturating_sub(t) >= 10)
            || events.iter().any(|e| {
                matches!(
                    e.kind.as_str(),
                    "privacy" | "detection" | "monitoring" | "action"
                )
            });
        if !tick.peers.is_empty() && tick.at != at {
            return Err("destination sample time mismatch".into());
        }
        let destinations = (cfg.network && !tick.peers.is_empty())
            .then(|| compression::pack(&tick.encode()))
            .transpose()?;
        let data = sample.then(|| compression::pack(&s.encode())).transpose()?;
        let since = at.saturating_sub((cfg.retention_days as i64).saturating_mul(DAY));
        self.db.transaction(|| {
            if let Some(data) = &data {
                // Keep the first sample per 15 minutes, one per minute for a week,
                // and the rest for a day. An expiry index avoids rescanning history.
                let first = |width| {
                    self.last_sample
                        .is_none_or(|t| t.div_euclid(width) != at.div_euclid(width))
                };
                let expires = if first(900) {
                    i64::MAX
                } else if first(60) {
                    at.saturating_add(7 * DAY)
                } else {
                    at.saturating_add(DAY)
                };
                self.db.exec(
                    "INSERT INTO snapshots(at,expires,data) VALUES(?,?,?)
                     ON CONFLICT(at) DO UPDATE SET data=excluded.data,
                     expires=max(expires,excluded.expires)",
                    &[Int(at), Int(expires), Blob(data)],
                )?;
            }
            let anchor = if sample {
                at
            } else {
                self.last_sample.unwrap_or(at)
            };
            self.record_graph(s, anchor)?;
            if let Some(data) = &destinations {
                self.db.exec(
                    "INSERT OR REPLACE INTO destination_samples(at,data) VALUES(?,?)",
                    &[Int(at), Blob(data)],
                )?;
            }
            for e in events {
                let meta = e.process.as_ref().map(Value::encode);
                self.db.exec(
                    "INSERT INTO events(at,kind,level,data,process_meta) VALUES(?,?,?,?,?)",
                    &[
                        Int(e.at),
                        Text(&e.kind),
                        Text(&e.level),
                        Blob(&e.encode_base()),
                        meta.as_deref().map_or(Null, Blob),
                    ],
                )?;
            }
            self.db
                .exec("DELETE FROM snapshots WHERE expires < ?", &[Int(at)])?;
            self.db
                .exec("DELETE FROM snapshots WHERE at < ?", &[Int(since)])?;
            self.db
                .exec("DELETE FROM events WHERE at < ?", &[Int(since)])?;
            self.db.exec(
                "DELETE FROM destination_samples WHERE at < ?",
                &[Int(since)],
            )?;
            self.prune(cfg.budget_gib.saturating_mul(1 << 30))
        })?;
        if sample {
            self.last_sample = Some(at);
        }
        Ok(())
    }

    fn prune(&self, bytes: u64) -> Result<(), String> {
        // Leave headroom for the WAL. FULL auto-vacuum returns freed pages on commit.
        let pages = (bytes - bytes / 20) / self.page_size;
        loop {
            let used = self
                .db
                .number("PRAGMA page_count")?
                .ok_or("missing page count")?
                - self
                    .db
                    .number("PRAGMA freelist_count")?
                    .ok_or("missing free page count")?;
            if used as u64 <= pages {
                return Ok(());
            }
            // Walk time indexes, never materializing or sorting the whole DB.
            let batch = self.db.number("SELECT at FROM snapshots UNION ALL SELECT at FROM events UNION ALL SELECT at FROM destination_samples ORDER BY at LIMIT 1 OFFSET 255")?;
            let cutoff = match batch {
                Some(t) => Some(t),
                None => self.db.number(
                    "SELECT at FROM snapshots UNION ALL SELECT at FROM events UNION ALL SELECT at FROM destination_samples ORDER BY at LIMIT 1",
                )?,
            };
            let Some(t) = cutoff else { return Ok(()) };
            self.db
                .exec("DELETE FROM snapshots WHERE at <= ?", &[Int(t)])?;
            self.db
                .exec("DELETE FROM events WHERE at <= ?", &[Int(t)])?;
            self.db
                .exec("DELETE FROM destination_samples WHERE at <= ?", &[Int(t)])?;
        }
    }

    pub fn events(
        &self,
        since: i64,
        until: i64,
        kind: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<Event>, String> {
        self.events_with_level(since, until, kind, query, "", limit)
    }

    pub fn events_with_level(
        &self,
        since: i64,
        until: i64,
        kind: &str,
        query: &str,
        level: &str,
        limit: usize,
    ) -> Result<Vec<Event>, String> {
        self.filtered_events((since, until), kind, query, level, None, limit)
    }

    pub(crate) fn filtered_events(
        &self,
        (since, until): (i64, i64),
        kind: &str,
        query: &str,
        level: &str,
        category: Option<&str>,
        limit: usize,
    ) -> Result<Vec<Event>, String> {
        let query = query.to_lowercase();
        let mut out = Vec::new();
        if limit > 0 {
            self.visit_filtered(since, until, kind, level, |e| {
                if (category.is_none() || category == e.category())
                    && (query.is_empty() || matches_query(&e, &query))
                {
                    out.push(e);
                }
                out.len() < limit
            })?;
        }
        Ok(out)
    }

    /// Visit newest first without collecting the range. Return false to stop early.
    pub fn visit_events(
        &self,
        since: i64,
        until: i64,
        kind: &str,
        visit: impl FnMut(Event) -> bool,
    ) -> Result<(), String> {
        self.visit_filtered(since, until, kind, "", visit)
    }

    fn visit_filtered(
        &self,
        since: i64,
        until: i64,
        kind: &str,
        level: &str,
        mut visit: impl FnMut(Event) -> bool,
    ) -> Result<(), String> {
        let mut sql = format!("{} WHERE at BETWEEN ? AND ?", self.event_select);
        let mut args = vec![Int(since), Int(until)];
        if !kind.is_empty() {
            sql.push_str(" AND kind=?");
            args.push(Text(kind));
        }
        if !level.is_empty() {
            sql.push_str(" AND level=?");
            args.push(Text(level));
        }
        sql.push_str(" ORDER BY at DESC,rowid DESC");
        let mut rows = self.db.query(&sql, &args)?;
        while let Some(e) = rows.next_event()? {
            if !visit(e) {
                break;
            }
        }
        Ok(())
    }

    /// The closest event of a kind, at a time or on one side of it, that `keep` accepts.
    pub(crate) fn event_beside(
        &self,
        at: i64,
        kind: &str,
        forward: bool,
        keep: impl Fn(&Event) -> bool,
    ) -> Result<Option<Event>, String> {
        let direction = if forward {
            ">= ? ORDER BY at"
        } else {
            "<= ? ORDER BY at DESC"
        };
        let sql = format!("{} WHERE kind=? AND at {direction}", self.event_select);
        let mut rows = self.db.query(&sql, &[Text(kind), Int(at)])?;
        while let Some(e) = rows.next_event()? {
            if keep(&e) {
                return Ok(Some(e));
            }
        }
        Ok(None)
    }

    /// The processor load of every sample in a range, oldest first. Time and load are the first
    /// things in a snapshot, so this reads a whole day faster than a few complete samples.
    pub(crate) fn loads(&self, since: i64, until: i64) -> Result<Vec<(i64, f64)>, String> {
        let mut rows = self.db.query(
            "SELECT substr(data,1,1024) FROM snapshots WHERE at BETWEEN ? AND ? ORDER BY at",
            &[Int(since), Int(until)],
        )?;
        let mut out = Vec::new();
        while let Some(bytes) = rows.next_blob()? {
            let first = compression::start(bytes, 21);
            let load = first.strip_prefix(b"OVL1").and_then(|mut rest| {
                let at = i64::read(&mut rest)?;
                Some((at, Option::<f64>::read(&mut rest)?.unwrap_or(0.)))
            });
            out.extend(load); // one bad sample is only skipped
        }
        Ok(out)
    }

    /// Seek one end of a time range by primary key, without loading snapshot data.
    pub(crate) fn sample_time(
        &self,
        since: i64,
        until: i64,
        latest: bool,
    ) -> Result<Option<i64>, String> {
        let sql = if latest {
            "SELECT at FROM snapshots WHERE at BETWEEN ? AND ? ORDER BY at DESC LIMIT 1"
        } else {
            "SELECT at FROM snapshots WHERE at BETWEEN ? AND ? ORDER BY at LIMIT 1"
        };
        self.db.query(sql, &[Int(since), Int(until)])?.next_number()
    }

    pub fn snapshot(&self, at: i64) -> Result<Option<Snapshot>, String> {
        Ok(self.series(i64::MIN, at, 1)?.pop())
    }

    pub fn after(&self, at: i64) -> Result<Option<Snapshot>, String> {
        let mut rows = self.db.query(
            "SELECT data FROM snapshots WHERE at > ? ORDER BY at LIMIT 1",
            &[Int(at)],
        )?;
        rows.next_blob()?
            .map(|b| {
                Snapshot::decode(&compression::unpack(b)?)
                    .ok_or_else(|| "invalid snapshot record".into())
            })
            .transpose()
    }

    pub fn series(&self, since: i64, until: i64, limit: usize) -> Result<Vec<Snapshot>, String> {
        let mut rows = self.db.query(
            "SELECT data FROM snapshots WHERE at BETWEEN ? AND ? ORDER BY at DESC",
            &[Int(since), Int(until)],
        )?;
        let mut out = Vec::new();
        while out.len() < limit
            && let Some(bytes) = rows.next_blob()?
        {
            out.push(
                Snapshot::decode(&compression::unpack(bytes)?).ok_or("invalid snapshot record")?,
            );
        }
        out.reverse();
        Ok(out)
    }

    /// Append one confirmed local action. No daemon socket accepts control requests.
    pub(crate) fn audit(path: &Path, event: &Event) -> Result<(), String> {
        let file = private_file(path, false).map_err(|e| e.to_string())?;
        let db = Db::open(&file, true)?;
        db.exec("PRAGMA busy_timeout=500", &[])?;
        db.exec("PRAGMA trusted_schema=OFF", &[])?;
        db.exec(
            "INSERT INTO events(at,kind,level,data) VALUES(?,'action','info',?)",
            &[Int(event.at), Blob(&event.encode_base())],
        )
    }

    /// Network clears also remove counter samples. Full snapshots span many categories.
    pub fn clear(&mut self, kind: &str) -> Result<(), String> {
        if !self.write {
            return Err("history is read-only".into());
        }
        let snapshots = matches!(kind, "snapshots" | "all");
        self.db.transaction(|| {
            if snapshots {
                self.db.exec("DELETE FROM snapshots", &[])?;
            }
            if snapshots || kind == "network" {
                self.db.exec("DELETE FROM destination_samples", &[])?;
            }
            match kind {
                "all" => self.db.exec("DELETE FROM events", &[]),
                "snapshots" => Ok(()),
                _ => self
                    .db
                    .exec("DELETE FROM events WHERE kind=?", &[Text(kind)]),
            }
        })?;
        if snapshots {
            self.last_sample = None;
        }
        // Best effort: an active reader may still hold a previous snapshot.
        self.db.exec("PRAGMA wal_checkpoint(TRUNCATE)", &[])
    }
}

fn matches_query(e: &Event, query: &str) -> bool {
    [
        e.category().unwrap_or_default(),
        &e.kind,
        &e.action,
        &e.level,
        &e.resource,
        &e.app,
        &e.title,
        &e.detail,
    ]
    .iter()
    .any(|s| s.to_lowercase().contains(query))
        || e.pid.is_some_and(|pid| pid.to_string().contains(query))
        || e.process.as_ref().is_some_and(|p| {
            p.exe.to_lowercase().contains(query)
                || p.user.to_lowercase().contains(query)
                || p.ppid.to_string().contains(query)
        })
}

#[cfg(test)]
mod tests;
