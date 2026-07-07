//! SQLite persistence (rusqlite, WAL). Notes are append-only; workstreams
//! carry a status; snapshots are stored only when something changed.

use crate::model::{
    AgentKind, BoardRow, Bullet, Candidate, Detail, Field, FilesChanged, HistoryEntry, NewBullet,
    Note, SnapData, Snapshot, Status, Workstream,
};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::path::Path;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS workstream (
    id            INTEGER PRIMARY KEY,
    name          TEXT NOT NULL,
    repo_path     TEXT NOT NULL,
    branch        TEXT NOT NULL,
    agent_kind    TEXT NOT NULL,
    tmux_target   TEXT,
    created_at    TEXT NOT NULL,
    status        TEXT NOT NULL,
    status_since  TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS agent_snapshot (
    id                 INTEGER PRIMARY KEY,
    workstream_id      INTEGER NOT NULL REFERENCES workstream(id),
    ts                 TEXT NOT NULL,
    status             TEXT NOT NULL,
    last_command       TEXT,
    files_changed_json TEXT NOT NULL,
    summary            TEXT,
    exit_code          INTEGER,
    pane_alive         INTEGER NOT NULL DEFAULT 1
);
CREATE TABLE IF NOT EXISTS suspend_note (
    id             INTEGER PRIMARY KEY,
    workstream_id  INTEGER NOT NULL REFERENCES workstream(id),
    ts             TEXT NOT NULL,
    duration_secs  INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS bullet (
    id            INTEGER PRIMARY KEY,
    note_id       INTEGER NOT NULL REFERENCES suspend_note(id),
    field         TEXT NOT NULL,
    ord           INTEGER NOT NULL,
    text          TEXT NOT NULL,
    resolved      INTEGER NOT NULL DEFAULT 0,
    carried_from  INTEGER REFERENCES bullet(id)
);
CREATE TABLE IF NOT EXISTS archive_event (
    id             INTEGER PRIMARY KEY,
    workstream_id  INTEGER NOT NULL REFERENCES workstream(id),
    ts             TEXT NOT NULL,
    kind           TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_snapshot_ws ON agent_snapshot(workstream_id, ts);
CREATE INDEX IF NOT EXISTS idx_note_ws ON suspend_note(workstream_id, ts);
CREATE INDEX IF NOT EXISTS idx_bullet_note ON bullet(note_id, field, ord);
";

/// Idempotent column additions for databases created by older versions.
fn migrate(conn: &Connection) -> Result<()> {
    let mut stmt = conn.prepare("PRAGMA table_info(workstream)")?;
    let cols: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<rusqlite::Result<_>>()?;
    if !cols.iter().any(|c| c == "session_id") {
        conn.execute_batch("ALTER TABLE workstream ADD COLUMN session_id TEXT;")?;
    }
    Ok(())
}

pub struct Store {
    conn: Connection,
}

fn ts(dt: DateTime<Utc>) -> String {
    dt.to_rfc3339()
}

fn parse_ts(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s)
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now())
}

fn row_workstream(r: &Row) -> rusqlite::Result<Workstream> {
    Ok(Workstream {
        id: r.get("id")?,
        name: r.get("name")?,
        repo_path: r.get("repo_path")?,
        branch: r.get("branch")?,
        agent_kind: AgentKind::parse(&r.get::<_, String>("agent_kind")?),
        tmux_target: r.get("tmux_target")?,
        session_id: r.get("session_id")?,
        created_at: parse_ts(&r.get::<_, String>("created_at")?),
        status: Status::parse(&r.get::<_, String>("status")?),
        status_since: parse_ts(&r.get::<_, String>("status_since")?),
    })
}

fn row_snapshot(r: &Row) -> rusqlite::Result<Snapshot> {
    let files: FilesChanged =
        serde_json::from_str(&r.get::<_, String>("files_changed_json")?).unwrap_or_default();
    Ok(Snapshot {
        id: r.get("id")?,
        workstream_id: r.get("workstream_id")?,
        ts: parse_ts(&r.get::<_, String>("ts")?),
        data: SnapData {
            status: Status::parse(&r.get::<_, String>("status")?),
            last_command: r.get("last_command")?,
            files,
            summary: r.get("summary")?,
            exit_code: r.get("exit_code")?,
            pane_alive: r.get::<_, i64>("pane_alive")? != 0,
        },
    })
}

fn row_bullet(r: &Row) -> rusqlite::Result<Bullet> {
    Ok(Bullet {
        id: r.get("id")?,
        note_id: r.get("note_id")?,
        field: Field::parse(&r.get::<_, String>("field")?),
        ord: r.get("ord")?,
        text: r.get("text")?,
        resolved: r.get::<_, i64>("resolved")? != 0,
        carried_from: r.get("carried_from")?,
    })
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)
            .with_context(|| format!("cannot open {}", path.display()))?;
        let _: String = conn.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
        conn.execute_batch("PRAGMA foreign_keys=ON;")?;
        conn.execute_batch(SCHEMA)?;
        migrate(&conn)?;
        Ok(Store { conn })
    }

    pub fn workstream(&self, id: i64) -> Result<Workstream> {
        Ok(self
            .conn
            .query_row("SELECT * FROM workstream WHERE id=?1", [id], row_workstream)?)
    }

    /// Track a discovered candidate. Reuses a live workstream for the same
    /// session, pane, or repo+branch; reopens an archived one instead of
    /// duplicating it. Known identities are never clobbered with NULLs.
    pub fn track(&mut self, c: &Candidate, now: DateTime<Utc>) -> Result<Workstream> {
        let existing: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM workstream
                 WHERE status != 'archived' AND (
                       (?1 IS NOT NULL AND session_id = ?1)
                    OR (?2 IS NOT NULL AND tmux_target = ?2)
                    OR (repo_path = ?3 AND branch = ?4))
                 ORDER BY id DESC LIMIT 1",
                params![c.session_id, c.tmux_target, c.repo_path, c.branch],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = existing {
            self.conn.execute(
                "UPDATE workstream SET tmux_target=COALESCE(?1, tmux_target),
                        session_id=COALESCE(?2, session_id), agent_kind=?3 WHERE id=?4",
                params![c.tmux_target, c.session_id, c.agent_kind.as_str(), id],
            )?;
            return self.workstream(id);
        }

        let archived: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM workstream
                 WHERE status = 'archived' AND repo_path = ?1 AND branch = ?2
                 ORDER BY id DESC LIMIT 1",
                params![c.repo_path, c.branch],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = archived {
            self.conn.execute(
                "UPDATE workstream SET status='running', status_since=?1, tmux_target=?2,
                        session_id=COALESCE(?3, session_id), agent_kind=?4 WHERE id=?5",
                params![ts(now), c.tmux_target, c.session_id, c.agent_kind.as_str(), id],
            )?;
            self.add_event(id, "reopened", now)?;
            return self.workstream(id);
        }

        self.conn.execute(
            "INSERT INTO workstream (name, repo_path, branch, agent_kind, tmux_target, session_id, created_at, status, status_since)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'running', ?7)",
            params![c.name, c.repo_path, c.branch, c.agent_kind.as_str(), c.tmux_target, c.session_id, ts(now)],
        )?;
        self.workstream(self.conn.last_insert_rowid())
    }

    /// Look up the non-archived workstream bound to a native session id
    /// (used to route Claude Code hook events).
    pub fn workstream_by_session(&self, session_id: &str) -> Result<Option<Workstream>> {
        Ok(self
            .conn
            .query_row(
                "SELECT * FROM workstream WHERE session_id = ?1 AND status != 'archived'
                 ORDER BY id DESC LIMIT 1",
                [session_id],
                row_workstream,
            )
            .optional()?)
    }

    pub fn active_workstreams(&self) -> Result<Vec<Workstream>> {
        let mut stmt = self
            .conn
            .prepare("SELECT * FROM workstream WHERE status != 'archived' ORDER BY id")?;
        let rows = stmt.query_map([], row_workstream)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn board(&self) -> Result<Vec<BoardRow>> {
        let mut out = Vec::new();
        for ws in self.active_workstreams()? {
            let note = self.latest_note_meta(ws.id)?;
            let (next_hint, note_ts) = match note {
                Some((note_id, note_ts)) => {
                    let hint: Option<String> = self
                        .conn
                        .query_row(
                            "SELECT text FROM bullet WHERE note_id=?1 AND field='next' ORDER BY ord LIMIT 1",
                            [note_id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    (hint, Some(note_ts))
                }
                None => (None, None),
            };
            let last_command: Option<String> = self
                .conn
                .query_row(
                    "SELECT last_command FROM agent_snapshot WHERE workstream_id=?1 ORDER BY ts DESC, id DESC LIMIT 1",
                    [ws.id],
                    |r| r.get(0),
                )
                .optional()?
                .flatten();
            out.push(BoardRow { ws, next_hint, note_ts, last_command });
        }
        Ok(out)
    }

    fn latest_note_meta(&self, ws_id: i64) -> Result<Option<(i64, DateTime<Utc>)>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, ts FROM suspend_note WHERE workstream_id=?1 ORDER BY ts DESC, id DESC LIMIT 1",
                [ws_id],
                |r| Ok((r.get::<_, i64>(0)?, parse_ts(&r.get::<_, String>(1)?))),
            )
            .optional()?)
    }

    pub fn latest_note(&self, ws_id: i64) -> Result<Option<Note>> {
        let meta = self.latest_note_meta(ws_id)?;
        let Some((note_id, note_ts)) = meta else { return Ok(None) };
        let duration_secs: i64 = self.conn.query_row(
            "SELECT duration_secs FROM suspend_note WHERE id=?1",
            [note_id],
            |r| r.get(0),
        )?;
        let mut stmt = self
            .conn
            .prepare("SELECT * FROM bullet WHERE note_id=?1 ORDER BY field, ord")?;
        let bullets = stmt
            .query_map([note_id], row_bullet)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(Some(Note { id: note_id, workstream_id: ws_id, ts: note_ts, duration_secs, bullets }))
    }

    /// Append a suspend note and flip the workstream to `suspended`.
    /// Rejects a note with no NEXT bullet — the ritual's one hard rule.
    pub fn insert_note(
        &mut self,
        ws_id: i64,
        duration_secs: i64,
        bullets: &[NewBullet],
        now: DateTime<Utc>,
    ) -> Result<Note> {
        if !bullets.iter().any(|b| b.field == Field::Next && !b.text.trim().is_empty()) {
            anyhow::bail!("NEXT is required: write the very first step on return");
        }
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO suspend_note (workstream_id, ts, duration_secs) VALUES (?1, ?2, ?3)",
            params![ws_id, ts(now), duration_secs],
        )?;
        let note_id = tx.last_insert_rowid();
        let mut ords = std::collections::HashMap::new();
        for b in bullets {
            if b.text.trim().is_empty() {
                continue;
            }
            let ord = ords.entry(b.field).or_insert(0i64);
            tx.execute(
                "INSERT INTO bullet (note_id, field, ord, text, resolved, carried_from)
                 VALUES (?1, ?2, ?3, ?4, 0, ?5)",
                params![note_id, b.field.as_str(), *ord, b.text.trim(), b.carried_from],
            )?;
            *ord += 1;
        }
        tx.execute(
            "UPDATE workstream SET status='suspended', status_since=?1 WHERE id=?2",
            params![ts(now), ws_id],
        )?;
        tx.commit()?;
        self.latest_note(ws_id)?.context("note vanished after insert")
    }

    pub fn resolve_bullet(&self, bullet_id: i64, resolved: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE bullet SET resolved=?1 WHERE id=?2",
            params![resolved as i64, bullet_id],
        )?;
        Ok(())
    }

    fn add_event(&self, ws_id: i64, kind: &str, now: DateTime<Utc>) -> Result<()> {
        self.conn.execute(
            "INSERT INTO archive_event (workstream_id, ts, kind) VALUES (?1, ?2, ?3)",
            params![ws_id, ts(now), kind],
        )?;
        Ok(())
    }

    pub fn mark_resumed(&mut self, ws_id: i64, now: DateTime<Utc>) -> Result<()> {
        self.add_event(ws_id, "resumed", now)?;
        self.conn.execute(
            "UPDATE workstream SET status='running', status_since=?1 WHERE id=?2",
            params![ts(now), ws_id],
        )?;
        Ok(())
    }

    pub fn archive(&mut self, ws_id: i64, now: DateTime<Utc>) -> Result<()> {
        self.add_event(ws_id, "archived", now)?;
        self.conn.execute(
            "UPDATE workstream SET status='archived', status_since=?1 WHERE id=?2",
            params![ts(now), ws_id],
        )?;
        Ok(())
    }

    /// Update the lifecycle status from a collector observation, unless the
    /// human owns the current state (suspended/archived).
    pub fn apply_status(&mut self, ws: &Workstream, observed: Status, now: DateTime<Utc>) -> Result<bool> {
        if matches!(ws.status, Status::Suspended | Status::Archived) || ws.status == observed {
            return Ok(false);
        }
        self.conn.execute(
            "UPDATE workstream SET status=?1, status_since=?2 WHERE id=?3",
            params![observed.as_str(), ts(now), ws.id],
        )?;
        Ok(true)
    }

    pub fn latest_snapshot(&self, ws_id: i64) -> Result<Option<Snapshot>> {
        Ok(self
            .conn
            .query_row(
                "SELECT * FROM agent_snapshot WHERE workstream_id=?1 ORDER BY ts DESC, id DESC LIMIT 1",
                [ws_id],
                row_snapshot,
            )
            .optional()?)
    }

    pub fn snapshot_at(&self, ws_id: i64, at: DateTime<Utc>) -> Result<Option<Snapshot>> {
        Ok(self
            .conn
            .query_row(
                "SELECT * FROM agent_snapshot WHERE workstream_id=?1 AND ts <= ?2 ORDER BY ts DESC, id DESC LIMIT 1",
                params![ws_id, ts(at)],
                row_snapshot,
            )
            .optional()?)
    }

    /// Insert a snapshot only if the material fields changed since the last
    /// one (summary churn alone doesn't count — scrollback moves constantly).
    pub fn insert_snapshot_if_changed(
        &mut self,
        ws_id: i64,
        data: &SnapData,
        now: DateTime<Utc>,
    ) -> Result<bool> {
        if let Some(prev) = self.latest_snapshot(ws_id)? {
            let p = &prev.data;
            if p.status == data.status
                && p.last_command == data.last_command
                && p.files == data.files
                && p.pane_alive == data.pane_alive
            {
                return Ok(false);
            }
        }
        self.conn.execute(
            "INSERT INTO agent_snapshot (workstream_id, ts, status, last_command, files_changed_json, summary, exit_code, pane_alive)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                ws_id,
                ts(now),
                data.status.as_str(),
                data.last_command,
                serde_json::to_string(&data.files)?,
                data.summary,
                data.exit_code,
                data.pane_alive as i64,
            ],
        )?;
        Ok(true)
    }

    pub fn detail(&self, ws_id: i64) -> Result<Detail> {
        let workstream = self.workstream(ws_id)?;
        let note = self.latest_note(ws_id)?;
        let at_suspend = match &note {
            Some(n) => self.snapshot_at(ws_id, n.ts)?,
            None => None,
        };
        let carry = note
            .as_ref()
            .map(|n| {
                n.field(Field::InFlight)
                    .filter(|b| !b.resolved)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        Ok(Detail { workstream, note, live: None, at_suspend, carry })
    }

    /// Full note + event history, newest first, optionally filtered by
    /// substring across workstream name, branch, and bullet text.
    pub fn history(&self, filter: Option<&str>) -> Result<Vec<HistoryEntry>> {
        let mut entries: Vec<HistoryEntry> = Vec::new();

        let mut stmt = self.conn.prepare(
            "SELECT n.ts, w.name, w.branch, n.id FROM suspend_note n
             JOIN workstream w ON w.id = n.workstream_id ORDER BY n.ts DESC LIMIT 500",
        )?;
        let notes = stmt.query_map([], |r| {
            Ok((
                parse_ts(&r.get::<_, String>(0)?),
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })?;
        for n in notes {
            let (nts, name, branch, note_id) = n?;
            let mut bs = self
                .conn
                .prepare("SELECT field, text FROM bullet WHERE note_id=?1 ORDER BY field, ord")?;
            let parts = bs
                .query_map([note_id], |r| {
                    Ok(format!(
                        "{}: {}",
                        Field::parse(&r.get::<_, String>(0)?).as_str(),
                        r.get::<_, String>(1)?
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            entries.push(HistoryEntry {
                ts: nts,
                workstream: name,
                branch,
                kind: "suspended".into(),
                text: parts.join(" · "),
            });
        }

        let mut stmt = self.conn.prepare(
            "SELECT e.ts, w.name, w.branch, e.kind FROM archive_event e
             JOIN workstream w ON w.id = e.workstream_id ORDER BY e.ts DESC LIMIT 500",
        )?;
        let events = stmt.query_map([], |r| {
            Ok(HistoryEntry {
                ts: parse_ts(&r.get::<_, String>(0)?),
                workstream: r.get(1)?,
                branch: r.get(2)?,
                kind: r.get(3)?,
                text: String::new(),
            })
        })?;
        for e in events {
            entries.push(e?);
        }

        entries.sort_by_key(|e| std::cmp::Reverse(e.ts));
        if let Some(f) = filter {
            let f = f.to_lowercase();
            entries.retain(|e| {
                e.workstream.to_lowercase().contains(&f)
                    || e.branch.to_lowercase().contains(&f)
                    || e.text.to_lowercase().contains(&f)
                    || e.kind.to_lowercase().contains(&f)
            });
        }
        entries.truncate(500);
        Ok(entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::AgentKind;

    fn store() -> Store {
        let dir = tempfile::tempdir().unwrap();
        // Keep the tempdir alive by leaking it: tests are short-lived.
        let path = dir.keep().join("test.db");
        Store::open(&path).unwrap()
    }

    fn candidate() -> Candidate {
        Candidate {
            tmux_target: Some("%3".into()),
            session_id: None,
            display: "dev:1 vim".into(),
            name: "myrepo".into(),
            repo_path: "/tmp/myrepo".into(),
            branch: "main".into(),
            agent_kind: AgentKind::ClaudeCode,
            command: "claude".into(),
        }
    }

    fn nb(field: Field, text: &str) -> NewBullet {
        NewBullet { field, text: text.into(), carried_from: None }
    }

    #[test]
    fn track_is_idempotent() {
        let mut s = store();
        let now = Utc::now();
        let a = s.track(&candidate(), now).unwrap();
        let b = s.track(&candidate(), now).unwrap();
        assert_eq!(a.id, b.id);
        assert_eq!(s.active_workstreams().unwrap().len(), 1);
    }

    #[test]
    fn track_reopens_archived() {
        let mut s = store();
        let now = Utc::now();
        let a = s.track(&candidate(), now).unwrap();
        s.archive(a.id, now).unwrap();
        let b = s.track(&candidate(), now).unwrap();
        assert_eq!(a.id, b.id);
        assert_eq!(b.status, Status::Running);
        let hist = s.history(None).unwrap();
        assert!(hist.iter().any(|e| e.kind == "reopened"));
    }

    #[test]
    fn track_matches_by_session_id() {
        let mut s = store();
        let now = Utc::now();
        let mut c = candidate();
        c.tmux_target = None;
        c.session_id = Some("sess-1".into());
        let a = s.track(&c, now).unwrap();

        // Same session rediscovered from a different cwd → same workstream,
        // and a later pane binding doesn't erase the session id.
        let mut c2 = c.clone();
        c2.repo_path = "/tmp/elsewhere".into();
        let b = s.track(&c2, now).unwrap();
        assert_eq!(a.id, b.id);

        let mut pane = candidate(); // tmux pane, same repo+branch, no session
        pane.session_id = None;
        let d = s.track(&pane, now).unwrap();
        assert_eq!(d.id, a.id);
        assert_eq!(d.session_id.as_deref(), Some("sess-1"));
        assert_eq!(d.tmux_target.as_deref(), Some("%3"));

        assert_eq!(
            s.workstream_by_session("sess-1").unwrap().unwrap().id,
            a.id
        );
        assert!(s.workstream_by_session("sess-2").unwrap().is_none());
    }

    #[test]
    fn migration_adds_session_id_to_v1_db() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.keep().join("old.db");
        // A database created before the session_id column existed.
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE workstream (
                id INTEGER PRIMARY KEY, name TEXT NOT NULL, repo_path TEXT NOT NULL,
                branch TEXT NOT NULL, agent_kind TEXT NOT NULL, tmux_target TEXT,
                created_at TEXT NOT NULL, status TEXT NOT NULL, status_since TEXT NOT NULL);
             INSERT INTO workstream VALUES (1,'old','/tmp/old','main','generic','%9',
                '2026-07-01T00:00:00Z','running','2026-07-01T00:00:00Z');",
        )
        .unwrap();
        drop(conn);
        let s = Store::open(&path).unwrap();
        let ws = s.workstream(1).unwrap();
        assert_eq!(ws.name, "old");
        assert_eq!(ws.session_id, None);
    }

    #[test]
    fn note_requires_next() {
        let mut s = store();
        let now = Utc::now();
        let ws = s.track(&candidate(), now).unwrap();
        let err = s.insert_note(ws.id, 30, &[nb(Field::Done, "a thing")], now);
        assert!(err.is_err());
        let err = s.insert_note(ws.id, 30, &[nb(Field::Next, "   ")], now);
        assert!(err.is_err());
    }

    #[test]
    fn suspend_and_carry_over() {
        let mut s = store();
        let now = Utc::now();
        let ws = s.track(&candidate(), now).unwrap();
        let note = s
            .insert_note(
                ws.id,
                42,
                &[
                    nb(Field::Next, "check red CI job"),
                    nb(Field::InFlight, "keep retry helper?"),
                    nb(Field::InFlight, "timing asserts flaky"),
                    nb(Field::Done, "landed scheduler fix"),
                ],
                now,
            )
            .unwrap();
        assert_eq!(note.duration_secs, 42);
        assert_eq!(s.workstream(ws.id).unwrap().status, Status::Suspended);

        let d = s.detail(ws.id).unwrap();
        assert_eq!(d.carry.len(), 2);
        assert_eq!(
            d.note.as_ref().unwrap().field(Field::Next).next().unwrap().text,
            "check red CI job"
        );

        // Resolve one open concern; carry shrinks.
        let open = d.carry[0].id;
        s.resolve_bullet(open, true).unwrap();
        assert_eq!(s.detail(ws.id).unwrap().carry.len(), 1);

        // Promote the survivor into the next note with lineage.
        let survivor = &s.detail(ws.id).unwrap().carry[0].clone();
        let note2 = s
            .insert_note(
                ws.id,
                12,
                &[
                    nb(Field::Next, "rerun the flaky test 10x"),
                    NewBullet {
                        field: Field::InFlight,
                        text: survivor.text.clone(),
                        carried_from: Some(survivor.id),
                    },
                ],
                now + chrono::Duration::minutes(1),
            )
            .unwrap();
        let carried = note2.field(Field::InFlight).next().unwrap();
        assert_eq!(carried.carried_from, Some(survivor.id));
    }

    #[test]
    fn empty_bullets_are_dropped() {
        let mut s = store();
        let now = Utc::now();
        let ws = s.track(&candidate(), now).unwrap();
        let note = s
            .insert_note(
                ws.id,
                5,
                &[nb(Field::Next, "run tests"), nb(Field::Done, ""), nb(Field::InFlight, "  ")],
                now,
            )
            .unwrap();
        assert_eq!(note.bullets.len(), 1);
    }

    #[test]
    fn board_carries_next_hint() {
        let mut s = store();
        let now = Utc::now();
        let ws = s.track(&candidate(), now).unwrap();
        s.insert_note(ws.id, 5, &[nb(Field::Next, "verify batch size arg")], now)
            .unwrap();
        let rows = s.board().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].next_hint.as_deref(), Some("verify batch size arg"));
        assert!(rows[0].note_ts.is_some());
    }

    #[test]
    fn snapshot_dedupe() {
        let mut s = store();
        let now = Utc::now();
        let ws = s.track(&candidate(), now).unwrap();
        let snap = SnapData {
            status: Status::Running,
            last_command: Some("cargo".into()),
            files: FilesChanged { files: vec!["a.rs".into()], shortstat: None },
            summary: Some("compiling".into()),
            exit_code: None,
            pane_alive: true,
        };
        assert!(s.insert_snapshot_if_changed(ws.id, &snap, now).unwrap());
        // Same material fields, different summary → no new row.
        let mut same = snap.clone();
        same.summary = Some("still compiling".into());
        assert!(!s.insert_snapshot_if_changed(ws.id, &same, now).unwrap());
        // Status change → new row.
        let mut changed = snap.clone();
        changed.status = Status::AwaitingInput;
        assert!(s.insert_snapshot_if_changed(ws.id, &changed, now).unwrap());
    }

    #[test]
    fn apply_status_respects_human_states() {
        let mut s = store();
        let now = Utc::now();
        let ws = s.track(&candidate(), now).unwrap();
        s.insert_note(ws.id, 5, &[nb(Field::Next, "run tests")], now).unwrap();
        let ws = s.workstream(ws.id).unwrap();
        assert!(!s.apply_status(&ws, Status::Running, now).unwrap());
        assert_eq!(s.workstream(ws.id).unwrap().status, Status::Suspended);

        s.mark_resumed(ws.id, now).unwrap();
        let ws = s.workstream(ws.id).unwrap();
        assert!(s.apply_status(&ws, Status::AwaitingInput, now).unwrap());
        assert_eq!(s.workstream(ws.id).unwrap().status, Status::AwaitingInput);
    }

    #[test]
    fn resume_delta_baseline() {
        let mut s = store();
        let t0 = Utc::now();
        let ws = s.track(&candidate(), t0).unwrap();
        let snap = SnapData {
            status: Status::Running,
            last_command: Some("cargo".into()),
            files: FilesChanged::default(),
            summary: None,
            exit_code: None,
            pane_alive: true,
        };
        s.insert_snapshot_if_changed(ws.id, &snap, t0).unwrap();
        s.insert_note(ws.id, 5, &[nb(Field::Next, "check output")], t0 + chrono::Duration::seconds(10))
            .unwrap();
        let mut later = snap.clone();
        later.status = Status::AwaitingInput;
        s.insert_snapshot_if_changed(ws.id, &later, t0 + chrono::Duration::seconds(60))
            .unwrap();
        let d = s.detail(ws.id).unwrap();
        assert_eq!(d.at_suspend.unwrap().data.status, Status::Running);
        assert_eq!(s.latest_snapshot(ws.id).unwrap().unwrap().data.status, Status::AwaitingInput);
    }

    #[test]
    fn history_filter() {
        let mut s = store();
        let now = Utc::now();
        let ws = s.track(&candidate(), now).unwrap();
        s.insert_note(ws.id, 5, &[nb(Field::Next, "verify migration output")], now)
            .unwrap();
        s.archive(ws.id, now).unwrap();
        assert_eq!(s.history(Some("migration")).unwrap().len(), 1);
        assert_eq!(s.history(Some("archived")).unwrap().len(), 1);
        assert_eq!(s.history(Some("nomatch-xyz")).unwrap().len(), 0);
        assert_eq!(s.history(None).unwrap().len(), 2);
    }
}
