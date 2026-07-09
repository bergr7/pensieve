//! Synchronous socket client used by the TUI. A reader thread feeds every
//! server line into a channel; requests block until their reply arrives,
//! stashing any `changed` events seen along the way.
//!
//! If the daemon dies mid-session (upgrade, crash, manual kill), the next
//! request reconnects once — respawning pensieved if needed — and retries,
//! instead of surfacing a bare broken pipe and taking the TUI down with it.

use crate::paths::Paths;
use crate::proto::{Envelope, Payload, Request, ServerMsg};
use anyhow::{Context, Result};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::sync::mpsc;
use std::time::Duration;

struct Conn {
    writer: UnixStream,
    rx: mpsc::Receiver<ServerMsg>,
}

/// One request/reply exchange, separating daemon-reported errors (which must
/// not be retried — resending a mutation could apply it twice) from transport
/// failures (daemon gone; safe to reconnect and resend).
enum Attempt {
    Ok(Payload),
    App(String),
    Transport(anyhow::Error),
}

impl Conn {
    fn open(paths: &Paths) -> Result<Conn> {
        let stream = UnixStream::connect(&paths.sock)
            .with_context(|| format!("cannot connect to {}", paths.sock.display()))?;
        let reader = stream.try_clone()?;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let buf = BufReader::new(reader);
            for line in buf.lines() {
                let Ok(line) = line else { break };
                if let Ok(msg) = serde_json::from_str::<ServerMsg>(&line) {
                    if tx.send(msg).is_err() {
                        break;
                    }
                }
            }
        });
        Ok(Conn { writer: stream, rx })
    }

    /// Open, auto-starting pensieved if it is not running yet.
    fn open_or_spawn(paths: &Paths) -> Result<Conn> {
        if let Ok(c) = Conn::open(paths) {
            return Ok(c);
        }
        spawn_daemon(paths)?;
        for _ in 0..40 {
            std::thread::sleep(Duration::from_millis(50));
            if let Ok(c) = Conn::open(paths) {
                return Ok(c);
            }
        }
        anyhow::bail!(
            "pensieved did not come up; check {} or run `pensieved` in a terminal",
            paths.log.display()
        )
    }

    fn attempt(&mut self, line: &str, id: u64, dirty: &mut bool) -> Attempt {
        if let Err(e) = self.writer.write_all(line.as_bytes()) {
            return Attempt::Transport(e.into());
        }
        loop {
            match self.rx.recv_timeout(Duration::from_secs(10)) {
                Ok(ServerMsg::Changed) => *dirty = true,
                Ok(ServerMsg::Reply { id: rid, result }) if rid == id => {
                    return match result {
                        Ok(payload) => Attempt::Ok(payload),
                        Err(msg) => Attempt::App(msg),
                    }
                }
                Ok(ServerMsg::Reply { .. }) => {} // stale reply from a timed-out request
                Err(e) => return Attempt::Transport(e.into()),
            }
        }
    }
}

pub struct Client {
    paths: Paths,
    conn: Conn,
    next_id: u64,
    dirty: bool,
}

impl Client {
    pub fn connect(paths: &Paths) -> Result<Client> {
        Ok(Client { conn: Conn::open(paths)?, paths: paths.clone(), next_id: 1, dirty: false })
    }

    /// Connect, auto-starting pensieved if it is not running yet.
    pub fn connect_or_spawn(paths: &Paths) -> Result<Client> {
        Ok(Client {
            conn: Conn::open_or_spawn(paths)?,
            paths: paths.clone(),
            next_id: 1,
            dirty: false,
        })
    }

    pub fn request(&mut self, req: Request) -> Result<Payload> {
        let id = self.next_id;
        self.next_id += 1;
        let mut line = serde_json::to_string(&Envelope { id, req })?;
        line.push('\n');
        match self.conn.attempt(&line, id, &mut self.dirty) {
            Attempt::Ok(payload) => Ok(payload),
            Attempt::App(msg) => Err(anyhow::Error::msg(msg)),
            Attempt::Transport(_) => {
                self.conn = Conn::open_or_spawn(&self.paths)
                    .context("lost connection to pensieved and could not restart it")?;
                // The daemon restarted (or we missed events while down): make
                // the TUI refetch even if the retried request isn't a fetch.
                self.dirty = true;
                match self.conn.attempt(&line, id, &mut self.dirty) {
                    Attempt::Ok(payload) => Ok(payload),
                    Attempt::App(msg) => Err(anyhow::Error::msg(msg)),
                    Attempt::Transport(e) => {
                        Err(e.context("lost connection to pensieved; reconnected, but the retry failed"))
                    }
                }
            }
        }
    }

    /// Drain pending events; true if the daemon reported state changes since
    /// the last call (the TUI refetches on true).
    pub fn take_dirty(&mut self) -> bool {
        while let Ok(msg) = self.conn.rx.try_recv() {
            if matches!(msg, ServerMsg::Changed) {
                self.dirty = true;
            }
        }
        std::mem::take(&mut self.dirty)
    }
}

fn spawn_daemon(paths: &Paths) -> Result<()> {
    let bin = std::env::current_exe()
        .ok()
        .and_then(|exe| {
            let sibling = exe.with_file_name("pensieved");
            sibling.exists().then_some(sibling)
        })
        .unwrap_or_else(|| "pensieved".into());
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&paths.log)?;
    std::process::Command::new(bin)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::from(log.try_clone()?))
        .stderr(std::process::Stdio::from(log))
        .spawn()
        .context("failed to start pensieved")?;
    Ok(())
}
