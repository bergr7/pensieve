//! The handoff TUI: stateless client over the daemon. Board, suspend ritual,
//! resume view, discover picker, archive.

mod archive;
mod board;
mod discover;
mod editor;
mod resume;
mod suspend;
mod vim;

use crate::client::Client;
use crate::model::{sort_board, BoardRow, Status};
use crate::proto::{Payload, Request};
use crate::theme::Theme;
use anyhow::Result;
use chrono::{DateTime, Utc};
use crossterm::event::{Event, KeyEvent, KeyEventKind};
use ratatui::widgets::Block;
use ratatui::Frame;
use std::time::{Duration, Instant};

pub fn run(client: Client) -> Result<()> {
    let mut terminal = ratatui::init();
    let result = App::new(client).and_then(|mut app| app.main_loop(&mut terminal));
    ratatui::restore();
    result
}

/// Strict-mode interception (`handoff suspend-popup <ws-id>`): the suspend
/// ritual alone, inside a tmux popup. Saving or backing out closes the popup;
/// backing out logs a `skipped` event.
pub fn run_popup(client: Client, ws_id: i64) -> Result<()> {
    let mut terminal = ratatui::init();
    let result = App::new(client).and_then(|mut app| {
        app.standalone = true;
        app.open_suspend(ws_id, false)?;
        if !matches!(app.view, View::Suspend(_)) {
            anyhow::bail!("workstream {ws_id} not found");
        }
        app.main_loop(&mut terminal)
    });
    ratatui::restore();
    result
}

// One View exists at a time on a single App; variant size spread is fine.
#[allow(clippy::large_enum_variant)]
pub(crate) enum View {
    Board,
    Discover(discover::DiscoverState),
    Suspend(suspend::SuspendState),
    Resume(resume::ResumeState),
    Archive(archive::ArchiveState),
}

pub(crate) struct App {
    pub client: Client,
    pub theme: Theme,
    pub view: View,
    pub board: Vec<BoardRow>,
    pub sel: usize,
    pub filter: String,
    pub filtering: bool,
    pub tick: u64,
    pub flash: Option<(String, bool, Instant)>, // message, is_error, when
    pub quit: bool,
    /// Popup mode: one suspend form, then exit (strict-mode interception).
    pub standalone: bool,
}

impl App {
    fn new(client: Client) -> Result<App> {
        let mut app = App {
            client,
            theme: Theme::detect(),
            view: View::Board,
            board: Vec::new(),
            sel: 0,
            filter: String::new(),
            filtering: false,
            tick: 0,
            flash: None,
            quit: false,
            standalone: false,
        };
        app.refresh_board()?;
        Ok(app)
    }

    fn main_loop(&mut self, terminal: &mut ratatui::DefaultTerminal) -> Result<()> {
        loop {
            if self.quit {
                return Ok(());
            }
            if self.client.take_dirty() {
                self.refresh_board()?;
            }
            terminal.draw(|f| self.draw(f))?;
            if crossterm::event::poll(Duration::from_millis(120))? {
                if let Event::Key(key) = crossterm::event::read()? {
                    if key.kind != KeyEventKind::Release {
                        self.on_key(key)?;
                    }
                }
            }
            self.tick = self.tick.wrapping_add(1);
        }
    }

    pub fn refresh_board(&mut self) -> Result<()> {
        if let Payload::Board { rows } = self.client.request(Request::Board)? {
            self.board = rows;
            sort_board(&mut self.board);
            let visible = self.visible_rows().len();
            if visible > 0 && self.sel >= visible {
                self.sel = visible - 1;
            }
        }
        Ok(())
    }

    /// Board rows after the `/` filter.
    pub fn visible_rows(&self) -> Vec<&BoardRow> {
        let f = self.filter.to_lowercase();
        self.board
            .iter()
            .filter(|r| {
                f.is_empty()
                    || r.ws.name.to_lowercase().contains(&f)
                    || r.ws.branch.to_lowercase().contains(&f)
            })
            .collect()
    }

    pub fn flash(&mut self, msg: impl Into<String>, is_error: bool) {
        self.flash = Some((msg.into(), is_error, Instant::now()));
    }

    pub fn flash_line(&self) -> Option<(&str, bool)> {
        match &self.flash {
            Some((msg, err, at)) if at.elapsed() < Duration::from_secs(3) => {
                Some((msg.as_str(), *err))
            }
            _ => None,
        }
    }

    fn draw(&mut self, f: &mut Frame) {
        f.render_widget(Block::new().style(self.theme.base()), f.area());
        match &self.view {
            View::Board => board::draw(self, f),
            View::Discover(_) => discover::draw(self, f),
            View::Suspend(_) => suspend::draw(self, f),
            View::Resume(_) => resume::draw(self, f),
            View::Archive(_) => archive::draw(self, f),
        }
    }

    fn on_key(&mut self, key: KeyEvent) -> Result<()> {
        match self.view {
            View::Board => board::on_key(self, key),
            View::Discover(_) => discover::on_key(self, key),
            View::Suspend(_) => suspend::on_key(self, key),
            View::Resume(_) => resume::on_key(self, key),
            View::Archive(_) => archive::on_key(self, key),
        }
    }

    /// Open the suspend ritual (optionally prefilling every field from the
    /// latest note — the amend path).
    pub fn open_suspend(&mut self, ws_id: i64, amend: bool) -> Result<()> {
        if let Payload::Detail { detail } = self.client.request(Request::Detail { workstream_id: ws_id })? {
            self.view = View::Suspend(suspend::SuspendState::new(*detail, &self.theme, amend));
        }
        Ok(())
    }

    pub fn open_resume(&mut self, ws_id: i64) -> Result<()> {
        if let Payload::Detail { detail } = self.client.request(Request::Detail { workstream_id: ws_id })? {
            if detail.note.is_none() {
                // Nothing to resume from; fall back to writing the first note.
                self.view = View::Suspend(suspend::SuspendState::new(*detail, &self.theme, false));
            } else {
                self.view = View::Resume(resume::ResumeState::new(*detail));
            }
        }
        Ok(())
    }

    pub fn show_board(&mut self) -> Result<()> {
        self.view = View::Board;
        self.refresh_board()
    }
}

/// Compact humanized age: 42s, 26m, 3h, 2d.
pub(crate) fn ago(from: DateTime<Utc>) -> String {
    let secs = (Utc::now() - from).num_seconds().max(0);
    match secs {
        0..=59 => format!("{secs}s"),
        60..=3599 => format!("{}m", secs / 60),
        3600..=86399 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86400),
    }
}

pub(crate) fn mmss(secs: u64) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

pub(crate) fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let cut: String = s.chars().take(max.saturating_sub(1)).collect();
        format!("{cut}…")
    }
}

/// Board state line for a workstream row.
pub(crate) fn state_line(row: &BoardRow) -> (Status, String) {
    let ws = &row.ws;
    match ws.status {
        Status::Running => {
            let doing = row
                .last_command
                .as_deref()
                .map(crate::model::gerund)
                .unwrap_or_else(|| "running…".into());
            (ws.status, format!("{doing} {}", ago(ws.status_since)))
        }
        Status::AwaitingInput => (ws.status, format!("awaiting your input · {}", ago(ws.status_since))),
        Status::Failed => (ws.status, format!("failed · {}", ago(ws.status_since))),
        Status::Suspended => {
            let age = row.note_ts.map(ago).unwrap_or_else(|| ago(ws.status_since));
            match &row.next_hint {
                Some(hint) => (ws.status, format!("suspended {age} — next: {hint}")),
                None => (ws.status, format!("suspended {age}")),
            }
        }
        Status::Archived => (ws.status, "archived".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mmss_formats() {
        assert_eq!(mmss(0), "0:00");
        assert_eq!(mmss(42), "0:42");
        assert_eq!(mmss(134), "2:14");
        assert_eq!(mmss(3600), "60:00");
    }

    #[test]
    fn ago_buckets() {
        assert_eq!(ago(Utc::now() - chrono::Duration::seconds(5)), "5s");
        assert_eq!(ago(Utc::now() - chrono::Duration::minutes(26)), "26m");
        assert_eq!(ago(Utc::now() - chrono::Duration::hours(3)), "3h");
        assert_eq!(ago(Utc::now() - chrono::Duration::days(2)), "2d");
    }

    #[test]
    fn truncate_respects_width() {
        assert_eq!(truncate("short", 10), "short");
        assert_eq!(truncate("a longer string here", 10), "a longer …");
    }
}
