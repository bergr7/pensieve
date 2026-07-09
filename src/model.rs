//! Shared domain types for the daemon, the store, and the TUI.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Running,
    AwaitingInput,
    Failed,
    Suspended,
    Archived,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Running => "running",
            Status::AwaitingInput => "awaiting_input",
            Status::Failed => "failed",
            Status::Suspended => "suspended",
            Status::Archived => "archived",
        }
    }

    pub fn parse(s: &str) -> Status {
        match s {
            "running" => Status::Running,
            "awaiting_input" => Status::AwaitingInput,
            "failed" => Status::Failed,
            "suspended" => Status::Suspended,
            _ => Status::Archived,
        }
    }

    /// Board ordering group: what needs the human floats to the top.
    pub fn priority_group(self) -> u8 {
        match self {
            Status::AwaitingInput | Status::Failed => 0,
            Status::Suspended => 1,
            Status::Running => 2,
            Status::Archived => 3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentKind {
    ClaudeCode,
    Codex,
    Generic,
}

impl AgentKind {
    pub fn as_str(self) -> &'static str {
        match self {
            AgentKind::ClaudeCode => "claude-code",
            AgentKind::Codex => "codex",
            AgentKind::Generic => "generic",
        }
    }

    pub fn parse(s: &str) -> AgentKind {
        match s {
            "claude-code" => AgentKind::ClaudeCode,
            "codex" => AgentKind::Codex,
            _ => AgentKind::Generic,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            AgentKind::ClaudeCode => "claude",
            AgentKind::Codex => "codex",
            AgentKind::Generic => "shell",
        }
    }

    /// Best-effort classification from a pane's foreground command.
    pub fn from_command(cmd: &str) -> AgentKind {
        let c = cmd.to_lowercase();
        if c.contains("claude") {
            AgentKind::ClaudeCode
        } else if c.contains("codex") {
            AgentKind::Codex
        } else {
            AgentKind::Generic
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    Done,
    InFlight,
    Next,
}

impl Field {
    pub fn as_str(self) -> &'static str {
        match self {
            Field::Done => "done",
            Field::InFlight => "in_flight",
            Field::Next => "next",
        }
    }

    pub fn parse(s: &str) -> Field {
        match s {
            "done" => Field::Done,
            "in_flight" => Field::InFlight,
            _ => Field::Next,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Workstream {
    pub id: i64,
    pub name: String,
    pub repo_path: String,
    pub branch: String,
    pub agent_kind: AgentKind,
    pub tmux_target: Option<String>,
    /// Native session identity (Claude Code session id) when known.
    #[serde(default)]
    pub session_id: Option<String>,
    pub created_at: DateTime<Utc>,
    pub status: Status,
    pub status_since: DateTime<Utc>,
    /// Enforcement flag: the human switched away without writing a note.
    /// Cleared by the next suspend note.
    #[serde(default)]
    pub needs_note: bool,
    /// Set by mark_resumed; consumed when the first post-resume activity is
    /// observed (the resumption-lag metric).
    #[serde(default)]
    pub resumed_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilesChanged {
    pub files: Vec<String>,
    pub shortstat: Option<String>,
}

/// What a collector observes at one point in time.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapData {
    pub status: Status,
    pub last_command: Option<String>,
    pub files: FilesChanged,
    pub summary: Option<String>,
    pub exit_code: Option<i64>,
    pub pane_alive: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub id: i64,
    pub workstream_id: i64,
    pub ts: DateTime<Utc>,
    pub data: SnapData,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Bullet {
    pub id: i64,
    pub note_id: i64,
    pub field: Field,
    pub ord: i64,
    pub text: String,
    pub resolved: bool,
    pub carried_from: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Note {
    pub id: i64,
    pub workstream_id: i64,
    pub ts: DateTime<Utc>,
    pub duration_secs: i64,
    pub bullets: Vec<Bullet>,
}

impl Note {
    pub fn field(&self, f: Field) -> impl Iterator<Item = &Bullet> {
        self.bullets.iter().filter(move |b| b.field == f)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewBullet {
    pub field: Field,
    pub text: String,
    pub carried_from: Option<i64>,
}

/// Something a collector found that could become a workstream: a tmux pane,
/// a Claude Code session (CLI or Desktop), or both when they line up.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Candidate {
    #[serde(default)]
    pub tmux_target: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    pub display: String,
    pub name: String,
    pub repo_path: String,
    pub branch: String,
    pub agent_kind: AgentKind,
    pub command: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BoardRow {
    pub ws: Workstream,
    pub next_hint: Option<String>,
    pub note_ts: Option<DateTime<Utc>>,
    pub last_command: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Detail {
    pub workstream: Workstream,
    pub note: Option<Note>,
    /// Fresh collector observation taken when the detail was requested.
    pub live: Option<SnapData>,
    /// Last stored snapshot at or before the latest note (delta baseline).
    pub at_suspend: Option<Snapshot>,
    /// Unresolved IN FLIGHT bullets from the latest note (suspend prefill).
    pub carry: Vec<Bullet>,
}

/// Locally instrumented success metrics (SPEC §11), computed from the
/// archive: suspend ritual duration, resumption lag, strict-mode skips.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Stats {
    pub note_count: i64,
    pub median_note_secs: Option<i64>,
    pub resumption_count: i64,
    pub median_resumption_secs: Option<i64>,
    pub skip_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub ts: DateTime<Utc>,
    pub workstream: String,
    pub branch: String,
    pub kind: String,
    pub text: String,
}

/// Board priority: awaiting/failed first, then suspended by oldest note,
/// then running; ties by how long the state has been held (oldest first).
pub fn sort_board(rows: &mut [BoardRow]) {
    rows.sort_by(|a, b| {
        let ga = a.ws.status.priority_group();
        let gb = b.ws.status.priority_group();
        ga.cmp(&gb).then_with(|| {
            if a.ws.status == Status::Suspended && b.ws.status == Status::Suspended {
                a.note_ts.cmp(&b.note_ts)
            } else {
                a.ws.status_since.cmp(&b.ws.status_since)
            }
        })
    });
}

const CONDITIONALS: &[&str] = &["if", "once", "when", "after", "unless", "before", "while"];

const VERBS: &[&str] = &[
    "add", "answer", "apply", "ask", "audit", "bump", "check", "clean", "close", "commit",
    "compare", "confirm", "continue", "debug", "decide", "delete", "deploy", "diff", "draft",
    "extend", "figure", "file", "finish", "fix", "grep", "inspect", "investigate", "kick",
    "land", "look", "measure", "merge", "move", "open", "pick", "profile", "push", "read",
    "rebase", "reply", "rerun", "re-run", "reproduce", "resolve", "respond", "restart",
    "retry", "revert", "review", "rewrite", "run", "see", "send", "ship", "skim", "split",
    "start", "test", "try", "update", "verify", "watch", "wire", "write",
];

/// Non-blocking quality nudge for NEXT bullet 1: does it start with an
/// imperative verb or a conditional? Amber signal only, never a gate.
pub fn next_starts_well(text: &str) -> bool {
    let first = text
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase();
    if first.is_empty() {
        return false;
    }
    CONDITIONALS.contains(&first.as_str()) || VERBS.contains(&first.as_str())
}

/// Failure heuristic for the generic collector: an agent that has exited back
/// to the shell with error-looking output gets flagged as failed.
pub fn looks_failed(last_line: &str) -> bool {
    last_line.contains("error:")
        || last_line.contains("error[")
        || last_line.contains("panicked at")
        || last_line.contains("FAILED")
        || last_line.contains("fatal:")
}

/// Map a foreground command to a gerund for the board's liveliness line.
pub fn gerund(cmd: &str) -> String {
    let base = cmd.trim_start_matches('-');
    match base {
        c if c.contains("claude") || c.contains("codex") => "working…".into(),
        "cargo" | "rustc" | "cc" | "clang" | "gcc" | "make" | "cmake" => "compiling…".into(),
        "npm" | "pnpm" | "yarn" | "bun" | "vite" | "tsc" | "webpack" => "building…".into(),
        "pytest" | "jest" | "vitest" | "go" => "testing…".into(),
        "git" => "syncing…".into(),
        "ssh" | "curl" | "wget" => "waiting on network…".into(),
        other => format!("{other}…"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn ws(id: i64, status: Status, since_min: i64) -> Workstream {
        Workstream {
            id,
            name: format!("ws{id}"),
            repo_path: "/tmp/x".into(),
            branch: "main".into(),
            agent_kind: AgentKind::Generic,
            tmux_target: None,
            session_id: None,
            created_at: Utc.with_ymd_and_hms(2026, 7, 1, 0, 0, 0).unwrap(),
            status,
            status_since: Utc.with_ymd_and_hms(2026, 7, 1, 0, 0, 0).unwrap()
                + chrono::Duration::minutes(since_min),
            needs_note: false,
            resumed_at: None,
        }
    }

    fn row(id: i64, status: Status, since_min: i64, note_min: Option<i64>) -> BoardRow {
        BoardRow {
            ws: ws(id, status, since_min),
            next_hint: None,
            note_ts: note_min.map(|m| {
                Utc.with_ymd_and_hms(2026, 7, 1, 0, 0, 0).unwrap() + chrono::Duration::minutes(m)
            }),
            last_command: None,
        }
    }

    #[test]
    fn board_sorts_needs_human_first() {
        let mut rows = vec![
            row(1, Status::Running, 0, None),
            row(2, Status::Suspended, 5, Some(5)),
            row(3, Status::AwaitingInput, 10, None),
            row(4, Status::Failed, 2, None),
        ];
        sort_board(&mut rows);
        let ids: Vec<i64> = rows.iter().map(|r| r.ws.id).collect();
        assert_eq!(ids, vec![4, 3, 2, 1]);
    }

    #[test]
    fn suspended_sorted_by_oldest_note() {
        let mut rows = vec![
            row(1, Status::Suspended, 0, Some(30)),
            row(2, Status::Suspended, 0, Some(10)),
        ];
        sort_board(&mut rows);
        assert_eq!(rows[0].ws.id, 2);
    }

    #[test]
    fn nudge_accepts_verbs_and_conditionals() {
        assert!(next_starts_well("check the red CI job first"));
        assert!(next_starts_well("If tests pass, merge"));
        assert!(next_starts_well("once the build is green, tag it"));
        assert!(next_starts_well("Rerun cargo test"));
    }

    #[test]
    fn nudge_flags_vague_openers() {
        assert!(!next_starts_well("the CI job"));
        assert!(!next_starts_well("maybe something with auth?"));
        assert!(!next_starts_well(""));
        assert!(!next_starts_well("   "));
    }

    #[test]
    fn failure_heuristic() {
        assert!(looks_failed("error: could not compile `pensieve`"));
        assert!(looks_failed("thread 'main' panicked at src/main.rs:3"));
        assert!(looks_failed("2 passed; 1 FAILED"));
        assert!(!looks_failed("0 failed, 44 passed"));
        assert!(!looks_failed("$ "));
    }

    #[test]
    fn agent_kind_from_command() {
        assert_eq!(AgentKind::from_command("claude"), AgentKind::ClaudeCode);
        assert_eq!(AgentKind::from_command("codex"), AgentKind::Codex);
        assert_eq!(AgentKind::from_command("zsh"), AgentKind::Generic);
    }

    #[test]
    fn status_roundtrip() {
        for s in [
            Status::Running,
            Status::AwaitingInput,
            Status::Failed,
            Status::Suspended,
            Status::Archived,
        ] {
            assert_eq!(Status::parse(s.as_str()), s);
        }
    }
}
