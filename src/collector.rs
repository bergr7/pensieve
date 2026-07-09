//! Collectors turn agent-session artifacts into normalized observations.
//! v1 ships the generic fallback: tmux panes + git state + process names.

use crate::model::{
    AgentKind, Candidate, FilesChanged, SnapData, Status, Workstream,
};
use std::path::Path;
use std::process::Command;

pub trait Collector: Send + Sync {
    fn discover(&self) -> Vec<Candidate>;
    fn snapshot(&self, ws: &Workstream) -> SnapData;
}

/// Foreground commands that mean "nothing is running" in a pane.
const SHELLS: &[&str] = &["sh", "bash", "zsh", "fish", "dash", "ksh", "nu", "tcsh"];

/// Our own binaries never become workstreams.
const SELF_BINS: &[&str] = &["pensieve", "pensieved"];

/// Field separator for tmux -F output. tmux sanitizes control characters and
/// non-ASCII in expanded formats to `_` (verified on tmux 3.7), so this must
/// be printable ASCII — a sequence no sane session name or path contains. A
/// pane that does contain it fails the field-count check and is skipped.
const SEP: &str = "|;|";

pub(crate) fn cmd_stdout(bin: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(bin).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn is_shell(cmd: &str) -> bool {
    SHELLS.contains(&cmd.trim_start_matches('-'))
}

/// (toplevel, branch) if `dir` is inside a git worktree.
pub(crate) fn git_repo(dir: &str) -> Option<(String, String)> {
    let out = cmd_stdout("git", &["-C", dir, "rev-parse", "--show-toplevel", "--abbrev-ref", "HEAD"])?;
    let mut lines = out.lines();
    let top = lines.next()?.trim().to_string();
    let branch = lines.next().unwrap_or("").trim().to_string();
    Some((top, branch))
}

pub(crate) fn git_changes(repo: &str) -> FilesChanged {
    let files = cmd_stdout("git", &["-C", repo, "status", "--porcelain"])
        .map(|out| {
            out.lines()
                .filter(|l| l.len() > 3)
                .map(|l| l[3..].trim().to_string())
                .take(30)
                .collect()
        })
        .unwrap_or_default();
    let shortstat = cmd_stdout("git", &["-C", repo, "diff", "--shortstat", "HEAD"])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    FilesChanged { files, shortstat }
}

pub(crate) struct Pane {
    pub(crate) id: String,
    pub(crate) session: String,
    pub(crate) window_index: String,
    pub(crate) window_name: String,
    pub(crate) command: String,
    pub(crate) path: String,
    /// Epoch seconds of the window's most recent activity (output or input);
    /// the enforcement layer's "was this session recently active" proxy.
    pub(crate) activity: Option<i64>,
}

pub(crate) fn list_panes() -> Vec<Pane> {
    let fmt = format!(
        "#{{pane_id}}{SEP}#{{session_name}}{SEP}#{{window_index}}{SEP}#{{window_name}}{SEP}#{{pane_current_command}}{SEP}#{{pane_current_path}}{SEP}#{{window_activity}}"
    );
    let Some(out) = cmd_stdout("tmux", &["list-panes", "-a", "-F", &fmt]) else {
        return Vec::new();
    };
    out.lines()
        .filter_map(|line| {
            let p: Vec<&str> = line.split(SEP).collect();
            if p.len() != 7 {
                return None;
            }
            Some(Pane {
                id: p[0].to_string(),
                session: p[1].to_string(),
                window_index: p[2].to_string(),
                window_name: p[3].to_string(),
                command: p[4].to_string(),
                path: p[5].to_string(),
                activity: p[6].parse().ok(),
            })
        })
        .collect()
}

fn pane_tail(pane_id: &str) -> Option<String> {
    let out = cmd_stdout("tmux", &["capture-pane", "-p", "-t", pane_id, "-S", "-12"])?;
    let line = out.lines().rev().find(|l| !l.trim().is_empty())?;
    let mut s = line.trim().to_string();
    if s.chars().count() > 160 {
        s = s.chars().take(160).collect();
    }
    Some(s)
}

/// Fans out to the native collectors, with the generic tmux/git collector as
/// the always-on fallback.
pub struct MultiCollector {
    generic: GenericCollector,
    claude: Option<crate::claude::ClaudeCollector>,
}

impl MultiCollector {
    pub fn detect() -> MultiCollector {
        MultiCollector {
            generic: GenericCollector,
            claude: crate::claude::ClaudeCollector::detect(),
        }
    }
}

impl Collector for MultiCollector {
    /// Native candidates first, then generic panes minus the ones a native
    /// candidate already covers (same pane, or a claude pane in a repo+branch
    /// a claude session already claims).
    fn discover(&self) -> Vec<Candidate> {
        let mut out: Vec<Candidate> =
            self.claude.as_ref().map(|c| c.discover()).unwrap_or_default();
        let generic = self.generic.discover();
        for g in generic {
            let covered = out.iter().any(|c| {
                (g.tmux_target.is_some() && c.tmux_target == g.tmux_target)
                    || (g.agent_kind == AgentKind::ClaudeCode
                        && c.repo_path == g.repo_path
                        && c.branch == g.branch)
            });
            if !covered {
                out.push(g);
            }
        }
        out
    }

    fn snapshot(&self, ws: &Workstream) -> SnapData {
        if ws.agent_kind == AgentKind::ClaudeCode && ws.session_id.is_some() {
            if let Some(claude) = &self.claude {
                return claude.snapshot(ws);
            }
        }
        self.generic.snapshot(ws)
    }
}

#[derive(Default)]
pub struct GenericCollector;

impl Collector for GenericCollector {
    fn discover(&self) -> Vec<Candidate> {
        list_panes()
            .into_iter()
            .filter(|p| !SELF_BINS.contains(&p.command.trim_start_matches('-')))
            .map(|p| {
                let (repo_path, branch) =
                    git_repo(&p.path).unwrap_or_else(|| (p.path.clone(), String::new()));
                let name = Path::new(&repo_path)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| repo_path.clone());
                Candidate {
                    tmux_target: Some(p.id.clone()),
                    session_id: None,
                    display: format!("{}:{} {}", p.session, p.window_index, p.window_name),
                    name,
                    repo_path,
                    branch,
                    agent_kind: AgentKind::from_command(&p.command),
                    command: p.command,
                }
            })
            .collect()
    }

    fn snapshot(&self, ws: &Workstream) -> SnapData {
        let pane = ws.tmux_target.as_deref().and_then(|target| {
            list_panes().into_iter().find(|p| p.id == target)
        });

        let (status, last_command, summary, pane_alive) = match pane {
            Some(p) => {
                let summary = pane_tail(&p.id);
                let status = if is_shell(&p.command) {
                    match &summary {
                        Some(line) if crate::model::looks_failed(line) => Status::Failed,
                        _ => Status::AwaitingInput,
                    }
                } else {
                    Status::Running
                };
                (status, Some(p.command), summary, true)
            }
            None => (
                Status::AwaitingInput,
                None,
                Some("tmux pane closed".to_string()),
                false,
            ),
        };

        SnapData {
            status,
            last_command,
            files: git_changes(&ws.repo_path),
            summary,
            exit_code: None,
            pane_alive,
        }
    }
}
