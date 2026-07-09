//! JSON-lines protocol over the unix socket between `pensieve` and `pensieved`.
//!
//! Client → daemon: one `Envelope` per line. Daemon → client: one `ServerMsg`
//! per line — either a reply correlated by id, or an unsolicited `changed`
//! event telling the client to refetch.

use crate::model::{BoardRow, Candidate, Detail, HistoryEntry, NewBullet, Stats};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Envelope {
    pub id: u64,
    pub req: Request,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    Board,
    Discover,
    Track { candidate: Candidate },
    Detail { workstream_id: i64 },
    Suspend { workstream_id: i64, duration_secs: i64, bullets: Vec<NewBullet> },
    MarkResumed {
        workstream_id: i64,
        /// How long the resume view was read before attaching.
        #[serde(default)]
        view_secs: Option<i64>,
    },
    Archive { workstream_id: i64 },
    ResolveBullet { bullet_id: i64, resolved: bool },
    History { filter: Option<String> },
    Stats,
    /// A Claude Code hook payload forwarded verbatim by `pensieve hook`.
    Hook { event: serde_json::Value },
    /// A tmux focus change forwarded by `pensieve focus-event` (enforcement).
    Focus { pane: String },
    /// Strict-mode escape hatch: the human left without a note, explicitly.
    Skip { workstream_id: i64 },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Payload {
    Board { rows: Vec<BoardRow> },
    Candidates { candidates: Vec<Candidate> },
    Detail { detail: Box<Detail> },
    History { entries: Vec<HistoryEntry> },
    Stats { stats: Stats },
    /// Reply to `Track`; `rebound` means an already-tracked workstream was
    /// switched to the selected session rather than a new one appearing.
    Tracked { rebound: bool },
    Unit,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMsg {
    Reply { id: u64, result: Result<Payload, String> },
    Changed,
}
