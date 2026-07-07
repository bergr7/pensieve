//! handoffd: watches agent sessions, persists state, serves the TUI over a
//! unix socket with a JSON-lines protocol.

use crate::collector::{Collector, MultiCollector};
use crate::model::sort_board;
use crate::paths::Paths;
use crate::proto::{Envelope, Payload, Request, ServerMsg};
use crate::store::Store;
use anyhow::Result;
use chrono::Utc;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;

const POLL_INTERVAL: Duration = Duration::from_secs(3);

type SharedStore = Arc<Mutex<Store>>;
type SharedCollector = Arc<dyn Collector>;

pub async fn run(paths: Paths) -> Result<()> {
    if UnixStream::connect(&paths.sock).await.is_ok() {
        anyhow::bail!("handoffd is already running on {}", paths.sock.display());
    }
    let _ = std::fs::remove_file(&paths.sock);

    let store: SharedStore = Arc::new(Mutex::new(Store::open(&paths.db)?));
    let collector: SharedCollector = Arc::new(MultiCollector::detect());
    let (tx, _) = broadcast::channel::<()>(64);

    let listener = UnixListener::bind(&paths.sock)?;
    eprintln!("handoffd listening on {}", paths.sock.display());

    {
        let store = store.clone();
        let collector = collector.clone();
        let tx = tx.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(POLL_INTERVAL);
            loop {
                interval.tick().await;
                let store = store.clone();
                let collector = collector.clone();
                let changed = tokio::task::spawn_blocking(move || poll_once(&store, &*collector))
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
                let tx = tx.clone();
                tokio::spawn(async move {
                    let _ = handle_conn(stream, store, collector, tx).await;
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
                        let tx = tx.clone();
                        let result = tokio::task::spawn_blocking(move || {
                            let (result, mutated) = process(env.req, &store, &*collector);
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
            s.track(&candidate, now).map(|_| Payload::Unit).map_err(|e| e.to_string()),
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
        Request::MarkResumed { workstream_id } => (
            s.mark_resumed(workstream_id, now).map(|_| Payload::Unit).map_err(|e| e.to_string()),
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
        // Hook payloads for untracked sessions are silently dropped: hooks
        // fire for every Claude session on the machine, tracked or not.
        Request::Hook { event } => {
            let ws = crate::claude::hook_transition(&event).and_then(|t| {
                s.workstream_by_session(&t.session_id).unwrap_or(None).map(|ws| (ws, t))
            });
            let Some((ws, t)) = ws else { return (Ok(Payload::Unit), false) };
            let changed = s.apply_status(&ws, t.status, now).unwrap_or(false);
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
