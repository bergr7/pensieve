//! Synchronous socket client used by the TUI. A reader thread feeds every
//! server line into a channel; requests block until their reply arrives,
//! stashing any `changed` events seen along the way.

use crate::paths::Paths;
use crate::proto::{Envelope, Payload, Request, ServerMsg};
use anyhow::{Context, Result};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::sync::mpsc;
use std::time::Duration;

pub struct Client {
    writer: UnixStream,
    rx: mpsc::Receiver<ServerMsg>,
    next_id: u64,
    dirty: bool,
}

impl Client {
    pub fn connect(paths: &Paths) -> Result<Client> {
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
        Ok(Client { writer: stream, rx, next_id: 1, dirty: false })
    }

    /// Connect, auto-starting handoffd if it is not running yet.
    pub fn connect_or_spawn(paths: &Paths) -> Result<Client> {
        if let Ok(c) = Client::connect(paths) {
            return Ok(c);
        }
        spawn_daemon(paths)?;
        for _ in 0..40 {
            std::thread::sleep(Duration::from_millis(50));
            if let Ok(c) = Client::connect(paths) {
                return Ok(c);
            }
        }
        anyhow::bail!(
            "handoffd did not come up; check {} or run `handoffd` in a terminal",
            paths.log.display()
        )
    }

    pub fn request(&mut self, req: Request) -> Result<Payload> {
        let id = self.next_id;
        self.next_id += 1;
        let mut line = serde_json::to_string(&Envelope { id, req })?;
        line.push('\n');
        self.writer.write_all(line.as_bytes())?;
        loop {
            match self.rx.recv_timeout(Duration::from_secs(10))? {
                ServerMsg::Changed => self.dirty = true,
                ServerMsg::Reply { id: rid, result } if rid == id => {
                    return result.map_err(anyhow::Error::msg)
                }
                ServerMsg::Reply { .. } => {} // stale reply from a timed-out request
            }
        }
    }

    /// Drain pending events; true if the daemon reported state changes since
    /// the last call (the TUI refetches on true).
    pub fn take_dirty(&mut self) -> bool {
        while let Ok(msg) = self.rx.try_recv() {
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
            let sibling = exe.with_file_name("handoffd");
            sibling.exists().then_some(sibling)
        })
        .unwrap_or_else(|| "handoffd".into());
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&paths.log)?;
    std::process::Command::new(bin)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::from(log.try_clone()?))
        .stderr(std::process::Stdio::from(log))
        .spawn()
        .context("failed to start handoffd")?;
    Ok(())
}
