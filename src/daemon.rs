//! pensieved: watches agent sessions, persists state, serves the TUI over a
//! unix socket with a JSON-lines protocol.

use crate::collector::{Collector, MultiCollector};
use crate::enforce::{self, Action, Config, EnforceMode, FocusTracker};
use crate::model::sort_board;
use crate::paths::Paths;
use crate::proto::{Envelope, Payload, Request, ServerMsg};
use crate::store::Store;
use anyhow::{Context as _, Result};
use chrono::Utc;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;

const POLL_INTERVAL: Duration = Duration::from_secs(3);
/// Re-assert tmux focus hooks every this many polls (~1 min): they live on
/// the tmux server and vanish when it restarts.
const HOOK_REASSERT_POLLS: u64 = 20;
/// One intercept popup per workstream per this window — a popup being opened
/// and closed itself moves focus, and that must not re-trigger.
const INTERCEPT_DEBOUNCE: Duration = Duration::from_secs(60);

type SharedStore = Arc<Mutex<Store>>;
type SharedCollector = Arc<dyn Collector>;

/// Enforcement state shared across connections (SPEC §7).
pub struct Enforcement {
    config: Config,
    tracker: Mutex<FocusTracker>,
    last_intercept: Mutex<HashMap<i64, Instant>>,
    /// The `pensieve` binary that tmux hooks and popups invoke.
    pensieve_bin: PathBuf,
}

impl Enforcement {
    fn new(paths: &Paths) -> Enforcement {
        let pensieve_bin = std::env::current_exe()
            .ok()
            .map(|e| e.with_file_name("pensieve"))
            .filter(|p| p.exists())
            .unwrap_or_else(|| PathBuf::from("pensieve"));
        Enforcement {
            config: Config::load(paths),
            tracker: Mutex::new(FocusTracker::default()),
            last_intercept: Mutex::new(HashMap::new()),
            pensieve_bin,
        }
    }

    fn assert_tmux_hooks(&self) {
        match self.config.mode {
            EnforceMode::Off => enforce::remove_tmux_hooks(),
            _ => {
                enforce::install_tmux_hooks(&self.pensieve_bin);
            }
        }
    }
}

pub async fn run(paths: Paths) -> Result<()> {
    if UnixStream::connect(&paths.sock).await.is_ok() {
        anyhow::bail!("pensieved is already running on {}", paths.sock.display());
    }
    let _ = std::fs::remove_file(&paths.sock);

    let store: SharedStore = Arc::new(Mutex::new(Store::open(&paths.db)?));
    let collector: SharedCollector = Arc::new(MultiCollector::detect());
    let enforcement = Arc::new(Enforcement::new(&paths));
    let (tx, _) = broadcast::channel::<()>(64);

    let listener = UnixListener::bind(&paths.sock)
        .with_context(|| format!("cannot listen on {}", paths.sock.display()))?;
    eprintln!("pensieved listening on {}", paths.sock.display());
    enforcement.assert_tmux_hooks();

    {
        let store = store.clone();
        let collector = collector.clone();
        let enforcement = enforcement.clone();
        let tx = tx.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(POLL_INTERVAL);
            let mut polls: u64 = 0;
            loop {
                interval.tick().await;
                polls += 1;
                let store = store.clone();
                let collector = collector.clone();
                let enforcement = enforcement.clone();
                let reassert = polls.is_multiple_of(HOOK_REASSERT_POLLS);
                let changed = tokio::task::spawn_blocking(move || {
                    if reassert {
                        enforcement.assert_tmux_hooks();
                    }
                    poll_once(&store, &*collector)
                })
                .await
                .unwrap_or(false);
                if changed {
                    let _ = tx.send(());
                }
            }
        });
    }

    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let (stream, _) = accepted?;
                let store = store.clone();
                let collector = collector.clone();
                let enforcement = enforcement.clone();
                let tx = tx.clone();
                tokio::spawn(async move {
                    let _ = handle_conn(stream, store, collector, enforcement, tx).await;
                });
            }
            _ = tokio::signal::ctrl_c() => break,
        }
    }

    let _ = std::fs::remove_file(&paths.sock);
    Ok(())
}

/// One collector sweep over every non-archived workstream.
fn poll_once(store: &SharedStore, collector: &dyn Collector) -> bool {
    let workstreams = {
        let s = store.lock().unwrap();
        match s.active_workstreams() {
            Ok(ws) => ws,
            Err(_) => return false,
        }
    };
    let mut changed = false;
    for ws in workstreams {
        let snap = collector.snapshot(&ws); // blocking: tmux + git subprocesses
        let mut s = store.lock().unwrap();
        changed |= s.insert_snapshot_if_changed(ws.id, &snap, Utc::now()).unwrap_or(false);
        changed |= s.apply_status(&ws, snap.status, Utc::now()).unwrap_or(false);
    }
    changed
}

async fn handle_conn(
    stream: UnixStream,
    store: SharedStore,
    collector: SharedCollector,
    enforcement: Arc<Enforcement>,
    tx: broadcast::Sender<()>,
) -> Result<()> {
    let mut rx = tx.subscribe();
    let (read_half, mut write_half) = stream.into_split();
    let mut lines = BufReader::new(read_half).lines();

    loop {
        tokio::select! {
            line = lines.next_line() => {
                let Some(line) = line? else { break };
                let msg = match serde_json::from_str::<Envelope>(&line) {
                    Ok(env) => {
                        let id = env.id;
                        let store = store.clone();
                        let collector = collector.clone();
                        let enforcement = enforcement.clone();
                        let tx = tx.clone();
                        let result = tokio::task::spawn_blocking(move || {
                            let (result, mutated) = process(env.req, &store, &*collector, &enforcement);
                            if mutated && result.is_ok() {
                                let _ = tx.send(());
                            }
                            result
                        })
                        .await
                        .unwrap_or_else(|e| Err(format!("daemon task panicked: {e}")));
                        ServerMsg::Reply { id, result }
                    }
                    Err(e) => ServerMsg::Reply { id: 0, result: Err(format!("bad request: {e}")) },
                };
                let mut out = serde_json::to_string(&msg)?;
                out.push('\n');
                write_half.write_all(out.as_bytes()).await?;
            }
            ev = rx.recv() => {
                match ev {
                    Ok(()) | Err(broadcast::error::RecvError::Lagged(_)) => {
                        let mut out = serde_json::to_string(&ServerMsg::Changed)?;
                        out.push('\n');
                        write_half.write_all(out.as_bytes()).await?;
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }
    Ok(())
}

/// Handle one request. Returns the reply and whether state was mutated
/// (mutations broadcast a `changed` event to every client).
fn process(
    req: Request,
    store: &SharedStore,
    collector: &dyn Collector,
    enforcement: &Enforcement,
) -> (Result<Payload, String>, bool) {
    let now = Utc::now();
    let mut s = store.lock().unwrap();
    match req {
        Request::Board => (
            s.board()
                .map(|mut rows| {
                    sort_board(&mut rows);
                    Payload::Board { rows }
                })
                .map_err(|e| e.to_string()),
            false,
        ),
        Request::Discover => {
            drop(s); // discovery shells out; don't hold the store lock
            let tracked: Vec<(Option<String>, Option<String>)> = {
                let s = store.lock().unwrap();
                s.active_workstreams()
                    .map(|ws| ws.into_iter().map(|w| (w.tmux_target, w.session_id)).collect())
                    .unwrap_or_default()
            };
            let candidates = collector
                .discover()
                .into_iter()
                .filter(|c| {
                    !tracked.iter().any(|(pane, session)| {
                        (c.tmux_target.is_some() && *pane == c.tmux_target)
                            || (c.session_id.is_some() && *session == c.session_id)
                    })
                })
                .collect();
            (Ok(Payload::Candidates { candidates }), false)
        }
        Request::Track { candidate } => (
            s.track(&candidate, now)
                .map(|(_, rebound)| Payload::Tracked { rebound })
                .map_err(|e| e.to_string()),
            true,
        ),
        Request::Detail { workstream_id } => {
            let detail = s.detail(workstream_id).map_err(|e| e.to_string());
            match detail {
                Ok(mut d) => {
                    let ws = d.workstream.clone();
                    drop(s);
                    d.live = Some(collector.snapshot(&ws));
                    (Ok(Payload::Detail { detail: Box::new(d) }), false)
                }
                Err(e) => (Err(e), false),
            }
        }
        Request::Suspend { workstream_id, duration_secs, bullets } => (
            s.insert_note(workstream_id, duration_secs, &bullets, now)
                .map(|_| Payload::Unit)
                .map_err(|e| e.to_string()),
            true,
        ),
        Request::MarkResumed { workstream_id, view_secs } => (
            s.mark_resumed(workstream_id, view_secs, now)
                .map(|_| Payload::Unit)
                .map_err(|e| e.to_string()),
            true,
        ),
        Request::Archive { workstream_id } => (
            s.archive(workstream_id, now).map(|_| Payload::Unit).map_err(|e| e.to_string()),
            true,
        ),
        Request::ResolveBullet { bullet_id, resolved } => (
            s.resolve_bullet(bullet_id, resolved).map(|_| Payload::Unit).map_err(|e| e.to_string()),
            true,
        ),
        Request::History { filter } => (
            s.history(filter.as_deref())
                .map(|entries| Payload::History { entries })
                .map_err(|e| e.to_string()),
            false,
        ),
        Request::Stats => (
            s.stats().map(|stats| Payload::Stats { stats }).map_err(|e| e.to_string()),
            false,
        ),
        Request::Skip { workstream_id } => (
            s.skip(workstream_id, now).map(|_| Payload::Unit).map_err(|e| e.to_string()),
            true,
        ),
        Request::Focus { pane } => {
            drop(s); // shells out to tmux; don't hold the store lock
            let changed = handle_focus(enforcement, store, &pane);
            (Ok(Payload::Unit), changed)
        }
        // Hook payloads for untracked sessions are silently dropped: hooks
        // fire for every Claude session on the machine, tracked or not.
        Request::Hook { event } => {
            let ws = crate::claude::hook_transition(&event).and_then(|t| {
                s.workstream_by_session(&t.session_id).unwrap_or(None).map(|ws| (ws, t))
            });
            let Some((ws, t)) = ws else { return (Ok(Payload::Unit), false) };
            let mut changed = s.apply_status(&ws, t.status, now).unwrap_or(false);
            // The first prompt after a resume closes the resumption-lag clock.
            if t.prompt && matches!(s.observe_activity(ws.id, now), Ok(Some(_))) {
                changed = true;
            }
            if changed {
                if let Some(summary) = t.summary {
                    let mut data = s
                        .latest_snapshot(ws.id)
                        .ok()
                        .flatten()
                        .map(|snap| snap.data)
                        .unwrap_or(crate::model::SnapData {
                            status: t.status,
                            last_command: None,
                            files: Default::default(),
                            summary: None,
                            exit_code: None,
                            pane_alive: true,
                        });
                    data.status = t.status;
                    data.summary = Some(summary);
                    let _ = s.insert_snapshot_if_changed(ws.id, &data, now);
                }
            }
            (Ok(Payload::Unit), changed)
        }
    }
}

/// Enforcement (SPEC §7): a focus event names the newly focused pane; if a
/// tracked, unsuspended workstream with recent activity was just departed,
/// strict mode pops the suspend ritual and nag mode badges the board row.
/// Returns whether board state changed.
fn handle_focus(enforcement: &Enforcement, store: &SharedStore, pane: &str) -> bool {
    // Track focus even when off, so flipping the config on mid-flight works.
    let departed = enforcement.tracker.lock().unwrap().on_focus(pane);
    let Some(departed) = departed else { return false };
    if enforcement.config.mode == EnforceMode::Off {
        return false;
    }
    let ws = {
        let s = store.lock().unwrap();
        s.workstream_by_pane(&departed).unwrap_or(None)
    };
    let Some(ws) = ws else { return false };
    let age = enforce::pane_activity_age(&departed); // blocking: tmux subprocess
    match enforce::should_intercept(&enforcement.config, ws.status, age) {
        Action::Nothing => false,
        Action::Badge => store.lock().unwrap().set_needs_note(ws.id).unwrap_or(false),
        Action::Intercept => {
            let changed = store.lock().unwrap().set_needs_note(ws.id).unwrap_or(false);
            let mut recent = enforcement.last_intercept.lock().unwrap();
            let debounced =
                recent.get(&ws.id).is_some_and(|t| t.elapsed() < INTERCEPT_DEBOUNCE);
            if !debounced {
                recent.insert(ws.id, Instant::now());
                enforce::spawn_popup(&enforcement.pensieve_bin, ws.id);
            }
            changed
        }
    }
}
