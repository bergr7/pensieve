//! Claude Code native collector (M2). Covers both the CLI and the Desktop
//! app: Desktop sessions keep their metadata under
//! `~/Library/Application Support/Claude/claude-code-sessions/` but write the
//! actual transcript to the same shared store the CLI uses —
//! `~/.claude/projects/<slug>/<session-id>.jsonl` (`cliSessionId` links them).
//!
//! The JSONL record schema is officially internal and version-unstable, so
//! everything here parses defensively via `serde_json::Value` and treats
//! hooks (`hook_transition`, fed by `pensieve hook`) as the authoritative
//! low-latency signal; tailing is the poll-time fallback that also recovers
//! state after daemon restarts.

use crate::collector::{git_changes, git_repo, list_panes, Collector};
use crate::model::{AgentKind, Candidate, FilesChanged, SnapData, Status, Workstream};
use serde_json::Value;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Transcripts untouched for longer than this stop showing up in discovery.
const DISCOVER_WINDOW: Duration = Duration::from_secs(24 * 3600);
/// A transcript that looks mid-turn but hasn't grown for this long is treated
/// as waiting — the session was likely killed or the app closed.
const STALE_AFTER: Duration = Duration::from_secs(5 * 60);
/// How much of the transcript tail to scan for state.
const TAIL_BYTES: u64 = 64 * 1024;
const MAX_CANDIDATES: usize = 40;

pub struct ClaudeCollector {
    projects_dir: PathBuf,
    desktop_dir: Option<PathBuf>,
}

impl ClaudeCollector {
    /// Present only when a Claude Code install has left transcripts behind.
    pub fn detect() -> Option<ClaudeCollector> {
        let config = std::env::var_os("CLAUDE_CONFIG_DIR")
            .map(PathBuf::from)
            .or_else(|| dirs::home_dir().map(|h| h.join(".claude")))?;
        let projects_dir = config.join("projects");
        if !projects_dir.is_dir() {
            return None;
        }
        let desktop_dir = dirs::home_dir()
            .map(|h| h.join("Library/Application Support/Claude/claude-code-sessions"))
            .filter(|d| d.is_dir());
        Some(ClaudeCollector { projects_dir, desktop_dir })
    }

    /// Find the transcript for a session id. The slug is derived from the
    /// session's cwd (which can differ from the repo toplevel), so try the
    /// obvious directory first, then scan.
    fn transcript_path(&self, ws: &Workstream, session_id: &str) -> Option<PathBuf> {
        let file = format!("{session_id}.jsonl");
        let guess = self.projects_dir.join(project_slug(&ws.repo_path)).join(&file);
        if guess.is_file() {
            return Some(guess);
        }
        let dirs = std::fs::read_dir(&self.projects_dir).ok()?;
        for entry in dirs.flatten() {
            let p = entry.path().join(&file);
            if p.is_file() {
                return Some(p);
            }
        }
        None
    }

    fn desktop_sessions(&self) -> Vec<DesktopMeta> {
        let Some(root) = &self.desktop_dir else { return Vec::new() };
        let mut out = Vec::new();
        // Layout: <root>/<install-id>/<workspace-id>/local_<uuid>.json
        for level1 in std::fs::read_dir(root).into_iter().flatten().flatten() {
            for level2 in std::fs::read_dir(level1.path()).into_iter().flatten().flatten() {
                for f in std::fs::read_dir(level2.path()).into_iter().flatten().flatten() {
                    let name = f.file_name();
                    let name = name.to_string_lossy();
                    if !name.starts_with("local_") || !name.ends_with(".json") {
                        continue;
                    }
                    let Ok(text) = std::fs::read_to_string(f.path()) else { continue };
                    let Ok(v) = serde_json::from_str::<Value>(&text) else { continue };
                    if let Some(meta) = DesktopMeta::from_value(&v) {
                        out.push(meta);
                    }
                }
            }
        }
        out
    }
}

struct DesktopMeta {
    cli_session_id: String,
    title: Option<String>,
    archived: bool,
}

impl DesktopMeta {
    fn from_value(v: &Value) -> Option<DesktopMeta> {
        Some(DesktopMeta {
            cli_session_id: v.get("cliSessionId")?.as_str()?.to_string(),
            title: v.get("title").and_then(Value::as_str).map(str::to_string),
            archived: v.get("isArchived").and_then(Value::as_bool).unwrap_or(false),
        })
    }
}

/// A status transition derived from a Claude Code hook payload.
pub struct HookTransition {
    pub session_id: String,
    pub status: Status,
    pub summary: Option<String>,
    /// True for `UserPromptSubmit` — the human acted, which is the signal
    /// that closes the resumption-lag clock.
    pub prompt: bool,
}

/// Map a hook payload (delivered by `pensieve hook` on the daemon socket) to
/// a status transition. Events per code.claude.com/docs/en/hooks:
/// `UserPromptSubmit`/`SessionStart` → running; `Stop` → the turn ended and
/// the agent waits; `Notification` → waiting (permission prompt, idle,
/// elicitation, …); `SessionEnd` → waiting with a note. Unknown events are
/// ignored so future hook types stay harmless.
pub fn hook_transition(event: &Value) -> Option<HookTransition> {
    let session_id = event.get("session_id").and_then(Value::as_str)?.to_string();
    let name = event.get("hook_event_name").and_then(Value::as_str)?;
    let (status, summary) = match name {
        "UserPromptSubmit" | "SessionStart" => (Status::Running, None),
        "Stop" => {
            let last = event
                .get("last_assistant_message")
                .and_then(Value::as_str)
                .and_then(|s| s.lines().find(|l| !l.trim().is_empty()))
                .map(|l| clip(l.trim(), 160));
            (Status::AwaitingInput, last)
        }
        "Notification" => {
            let msg = event.get("message").and_then(Value::as_str).map(|s| clip(s, 160));
            (Status::AwaitingInput, msg)
        }
        "SessionEnd" => (Status::AwaitingInput, Some("session ended".to_string())),
        _ => return None,
    };
    Some(HookTransition { session_id, status, summary, prompt: name == "UserPromptSubmit" })
}

/// Claude Code's project directory slug: every non-alphanumeric path char
/// becomes `-` (verified against `~/.claude/projects/` and the sessions doc).
pub fn project_slug(path: &str) -> String {
    path.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// What the transcript tail says the session is doing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TailState {
    pub status: Status,
    /// Last assistant text (or the reason for the status), one line.
    pub summary: Option<String>,
    /// Last tool invocation, e.g. "Bash: cargo test".
    pub last_tool: Option<String>,
    pub cwd: Option<String>,
    pub git_branch: Option<String>,
    pub session_id: Option<String>,
}

/// Derive session state from the last records of a transcript. Meta records
/// (`last-prompt`, `ai-title`, `queue-operation`, …) and subagent sidechains
/// are skipped; the newest main-chain user/assistant record decides:
/// assistant `end_turn` → the agent finished and is waiting on the human;
/// assistant `tool_use` or a user record (prompt or tool_result) → running;
/// an API-error assistant message → failed.
pub fn parse_tail(lines: impl Iterator<Item = String>) -> Option<TailState> {
    let mut state: Option<(Status, Option<String>)> = None;
    let mut summary = None;
    let mut last_tool = None;
    let mut cwd = None;
    let mut git_branch = None;
    let mut session_id = None;

    // Newest-first scan; each fact is taken from the first record that has it.
    for line in lines {
        let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
        if cwd.is_none() {
            cwd = v.get("cwd").and_then(Value::as_str).map(str::to_string);
        }
        if git_branch.is_none() {
            git_branch = v.get("gitBranch").and_then(Value::as_str).map(str::to_string);
        }
        if session_id.is_none() {
            session_id = v.get("sessionId").and_then(Value::as_str).map(str::to_string);
        }
        if v.get("isSidechain").and_then(Value::as_bool).unwrap_or(false) {
            continue;
        }
        let kind = v.get("type").and_then(Value::as_str).unwrap_or("");
        let msg = v.get("message");
        match kind {
            "assistant" => {
                if summary.is_none() {
                    summary = msg.and_then(text_content);
                }
                if last_tool.is_none() {
                    last_tool = msg.and_then(tool_content);
                }
                if state.is_none() {
                    let api_error = v
                        .get("isApiErrorMessage")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let stop = msg
                        .and_then(|m| m.get("stop_reason"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    state = Some(if api_error {
                        (Status::Failed, None)
                    } else if stop == "tool_use" {
                        (Status::Running, None)
                    } else {
                        // end_turn / stop_sequence / null: the turn is over.
                        (Status::AwaitingInput, None)
                    });
                }
            }
            // A fresh prompt or a tool result: the agent has work.
            "user" if state.is_none() => state = Some((Status::Running, None)),
            _ => {} // system, attachment, ai-title, last-prompt, mode, …
        }
        if state.is_some() && summary.is_some() && last_tool.is_some() && cwd.is_some() {
            break;
        }
    }

    let (status, _) = state?;
    Some(TailState { status, summary, last_tool, cwd, git_branch, session_id })
}

/// First line of an assistant message's text content, truncated.
fn text_content(msg: &Value) -> Option<String> {
    let content = msg.get("content")?.as_array()?;
    for c in content {
        if c.get("type").and_then(Value::as_str) == Some("text") {
            let text = c.get("text").and_then(Value::as_str)?;
            let line = text.lines().find(|l| !l.trim().is_empty())?;
            return Some(clip(line.trim(), 160));
        }
    }
    None
}

/// "ToolName" or "Bash: <command>" from an assistant tool_use block.
fn tool_content(msg: &Value) -> Option<String> {
    let content = msg.get("content")?.as_array()?;
    for c in content {
        if c.get("type").and_then(Value::as_str) != Some("tool_use") {
            continue;
        }
        let name = c.get("name").and_then(Value::as_str)?;
        if name == "Bash" {
            if let Some(cmd) = c.get("input").and_then(|i| i.get("command")).and_then(Value::as_str)
            {
                return Some(clip(&format!("Bash: {}", cmd.split('\n').next().unwrap_or(cmd)), 60));
            }
        }
        return Some(name.to_string());
    }
    None
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        s.chars().take(max).collect()
    }
}

/// Last `TAIL_BYTES` of a file as complete lines, newest first.
fn tail_lines(path: &Path) -> Option<Vec<String>> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let start = len.saturating_sub(TAIL_BYTES);
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = String::new();
    f.read_to_string(&mut buf).ok()?;
    let mut lines: Vec<String> = buf.lines().map(str::to_string).collect();
    if start > 0 && !lines.is_empty() {
        lines.remove(0); // partial first line after the seek
    }
    lines.reverse();
    Some(lines)
}

fn age(path: &Path) -> Option<Duration> {
    let mtime = std::fs::metadata(path).ok()?.modified().ok()?;
    SystemTime::now().duration_since(mtime).ok()
}

fn mins(d: Duration) -> u64 {
    d.as_secs() / 60
}

impl Collector for ClaudeCollector {
    /// Recent transcripts (CLI and Desktop share the store), newest first.
    /// Desktop metadata contributes titles and hides its archived sessions;
    /// a tmux pane running claude in the same directory gets bound so resume
    /// can attach it.
    fn discover(&self) -> Vec<Candidate> {
        let desktop = self.desktop_sessions();
        let panes = list_panes();
        let mut found: Vec<(SystemTime, Candidate)> = Vec::new();

        for dir in std::fs::read_dir(&self.projects_dir).into_iter().flatten().flatten() {
            for f in std::fs::read_dir(dir.path()).into_iter().flatten().flatten() {
                let path = f.path();
                if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                    continue;
                }
                let Some(sid) = path.file_stem().and_then(|s| s.to_str()).map(str::to_string)
                else {
                    continue;
                };
                let Ok(meta) = f.metadata() else { continue };
                let Ok(mtime) = meta.modified() else { continue };
                if SystemTime::now().duration_since(mtime).unwrap_or_default() > DISCOVER_WINDOW {
                    continue;
                }
                let Some(tail) = tail_lines(&path).and_then(|l| parse_tail(l.into_iter())) else {
                    continue;
                };
                let cwd = match &tail.cwd {
                    Some(c) => c.clone(),
                    None => continue,
                };
                let dmeta = desktop.iter().find(|d| d.cli_session_id == sid);
                if dmeta.is_some_and(|d| d.archived) {
                    continue;
                }
                let (repo_path, branch) = git_repo(&cwd).unwrap_or_else(|| {
                    (cwd.clone(), tail.git_branch.clone().unwrap_or_default())
                });
                let name = Path::new(&repo_path)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| repo_path.clone());
                let pane = panes
                    .iter()
                    .find(|p| p.path == cwd && p.command.to_lowercase().contains("claude"));
                let display = dmeta
                    .and_then(|d| d.title.clone())
                    .or_else(|| tail.summary.clone())
                    .unwrap_or_else(|| sid.clone());
                let command = match (dmeta, &pane) {
                    (Some(_), _) => "claude · desktop".to_string(),
                    (None, Some(p)) => format!("claude · tmux {}:{}", p.session, p.window_index),
                    (None, None) => "claude · cli".to_string(),
                };
                found.push((
                    mtime,
                    Candidate {
                        tmux_target: pane.map(|p| p.id.clone()),
                        session_id: Some(sid),
                        display,
                        name,
                        repo_path,
                        branch,
                        agent_kind: AgentKind::ClaudeCode,
                        command,
                    },
                ));
            }
        }

        found.sort_by_key(|(mtime, _)| std::cmp::Reverse(*mtime));
        found.truncate(MAX_CANDIDATES);
        found.into_iter().map(|(_, c)| c).collect()
    }

    fn snapshot(&self, ws: &Workstream) -> SnapData {
        let Some(sid) = ws.session_id.as_deref() else {
            return gone(ws, "no claude session bound");
        };
        let Some(path) = self.transcript_path(ws, sid) else {
            return gone(ws, "transcript gone");
        };
        let Some(tail) = tail_lines(&path).and_then(|l| parse_tail(l.into_iter())) else {
            return gone(ws, "transcript unreadable");
        };

        let mut status = tail.status;
        let mut summary = tail.summary;
        // A "running" transcript that stopped growing means the session was
        // killed or the app quit mid-turn — nobody is coming back to it.
        if status == Status::Running {
            if let Some(idle) = age(&path).filter(|a| *a > STALE_AFTER) {
                status = Status::AwaitingInput;
                summary = Some(format!("no session activity for {}m", mins(idle)));
            }
        }

        SnapData {
            status,
            last_command: tail.last_tool,
            files: repo_changes(&ws.repo_path),
            summary,
            exit_code: None,
            pane_alive: true,
        }
    }
}

fn repo_changes(repo_path: &str) -> FilesChanged {
    if git_repo(repo_path).is_some() {
        git_changes(repo_path)
    } else {
        FilesChanged::default()
    }
}

fn gone(ws: &Workstream, reason: &str) -> SnapData {
    SnapData {
        status: Status::AwaitingInput,
        last_command: None,
        files: repo_changes(&ws.repo_path),
        summary: Some(reason.to_string()),
        exit_code: None,
        pane_alive: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rev(lines: &[&str]) -> Option<TailState> {
        parse_tail(lines.iter().rev().map(|s| s.to_string()))
    }

    #[test]
    fn slug_matches_claude_code() {
        assert_eq!(
            project_slug("/Users/bernardo/repos/pensieve"),
            "-Users-bernardo-repos-pensieve"
        );
        assert_eq!(
            project_slug("/Users/b/repos/x/.claude/worktrees/wt_1"),
            "-Users-b-repos-x--claude-worktrees-wt-1"
        );
    }

    #[test]
    fn end_turn_means_awaiting() {
        let t = rev(&[
            r#"{"type":"user","cwd":"/r","sessionId":"s1","gitBranch":"main","message":{"role":"user","content":"do it"}}"#,
            r#"{"type":"assistant","message":{"role":"assistant","stop_reason":"end_turn","content":[{"type":"text","text":"Done.\nDetails."}]}}"#,
        ])
        .unwrap();
        assert_eq!(t.status, Status::AwaitingInput);
        assert_eq!(t.summary.as_deref(), Some("Done."));
        assert_eq!(t.cwd.as_deref(), Some("/r"));
        assert_eq!(t.session_id.as_deref(), Some("s1"));
    }

    #[test]
    fn tool_use_means_running() {
        let t = rev(&[
            r#"{"type":"assistant","cwd":"/r","message":{"stop_reason":"tool_use","content":[{"type":"tool_use","name":"Bash","input":{"command":"cargo test\necho hi"}}]}}"#,
        ])
        .unwrap();
        assert_eq!(t.status, Status::Running);
        assert_eq!(t.last_tool.as_deref(), Some("Bash: cargo test"));
    }

    #[test]
    fn trailing_tool_result_means_running() {
        let t = rev(&[
            r#"{"type":"assistant","message":{"stop_reason":"end_turn","content":[{"type":"text","text":"prior turn"}]}}"#,
            r#"{"type":"user","cwd":"/r","message":{"role":"user","content":[{"type":"tool_result"}]}}"#,
        ])
        .unwrap();
        assert_eq!(t.status, Status::Running);
    }

    #[test]
    fn meta_and_sidechain_records_are_skipped() {
        let t = rev(&[
            r#"{"type":"assistant","cwd":"/r","message":{"stop_reason":"end_turn","content":[{"type":"text","text":"main chain done"}]}}"#,
            r#"{"type":"assistant","isSidechain":true,"message":{"stop_reason":"tool_use","content":[{"type":"tool_use","name":"Read"}]}}"#,
            r#"{"type":"last-prompt","sessionId":"s1"}"#,
            r#"{"type":"ai-title"}"#,
        ])
        .unwrap();
        assert_eq!(t.status, Status::AwaitingInput);
        assert_eq!(t.summary.as_deref(), Some("main chain done"));
    }

    #[test]
    fn api_error_means_failed() {
        let t = rev(&[
            r#"{"type":"assistant","isApiErrorMessage":true,"message":{"stop_reason":null,"content":[{"type":"text","text":"API Error"}]}}"#,
        ])
        .unwrap();
        assert_eq!(t.status, Status::Failed);
    }

    #[test]
    fn unparseable_tail_is_none() {
        assert!(rev(&["not json", ""]).is_none());
        assert!(rev(&[r#"{"type":"ai-title"}"#]).is_none());
    }

    #[test]
    fn hook_events_map_to_transitions() {
        let stop: Value = serde_json::from_str(
            r#"{"session_id":"s1","hook_event_name":"Stop","last_assistant_message":"All tests pass.\nMore."}"#,
        )
        .unwrap();
        let t = hook_transition(&stop).unwrap();
        assert_eq!(t.status, Status::AwaitingInput);
        assert_eq!(t.summary.as_deref(), Some("All tests pass."));

        let notif: Value = serde_json::from_str(
            r#"{"session_id":"s1","hook_event_name":"Notification","notification_type":"permission_prompt","message":"Claude needs permission to run Bash"}"#,
        )
        .unwrap();
        let t = hook_transition(&notif).unwrap();
        assert_eq!(t.status, Status::AwaitingInput);
        assert!(t.summary.unwrap().contains("permission"));

        let prompt: Value =
            serde_json::from_str(r#"{"session_id":"s1","hook_event_name":"UserPromptSubmit"}"#)
                .unwrap();
        assert_eq!(hook_transition(&prompt).unwrap().status, Status::Running);

        let unknown: Value =
            serde_json::from_str(r#"{"session_id":"s1","hook_event_name":"PostToolBatch"}"#)
                .unwrap();
        assert!(hook_transition(&unknown).is_none());
        assert!(hook_transition(&serde_json::json!({"hook_event_name":"Stop"})).is_none());
    }

    #[test]
    fn desktop_meta_parses() {
        let v: Value = serde_json::from_str(
            r#"{"cliSessionId":"abc","title":"Fix the build","isArchived":false,"cwd":"/r"}"#,
        )
        .unwrap();
        let m = DesktopMeta::from_value(&v).unwrap();
        assert_eq!(m.cli_session_id, "abc");
        assert_eq!(m.title.as_deref(), Some("Fix the build"));
        assert!(!m.archived);
    }
}
