//! Archive: searchable history of notes and lifecycle events.

use super::{mmss, truncate, App, View};
use crate::model::{HistoryEntry, Stats};
use crate::proto::{Payload, Request};
use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

pub(crate) struct ArchiveState {
    pub entries: Vec<HistoryEntry>,
    pub stats: Option<Stats>,
    pub sel: usize,
    pub filter: String,
    pub filtering: bool,
}

impl ArchiveState {
    pub fn new(entries: Vec<HistoryEntry>, stats: Option<Stats>) -> ArchiveState {
        ArchiveState { entries, stats, sel: 0, filter: String::new(), filtering: false }
    }
}

/// The locally instrumented success metrics (SPEC §11), one dim line.
fn stats_line(stats: &Stats) -> Option<String> {
    if stats.note_count == 0 && stats.skip_count == 0 {
        return None;
    }
    let mut parts = Vec::new();
    if let Some(m) = stats.median_note_secs {
        parts.push(format!("median note {}", mmss(m.max(0) as u64)));
    }
    if let Some(m) = stats.median_resumption_secs {
        parts.push(format!("median resumption {}", mmss(m.max(0) as u64)));
    }
    if stats.skip_count > 0 {
        parts.push(format!("{} skipped", stats.skip_count));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" · "))
    }
}

pub(super) fn draw(app: &App, f: &mut Frame) {
    let t = app.theme;
    let View::Archive(st) = &app.view else { return };

    let [header, _, list, status, hints] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(f.area());

    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(" archive", t.accent()),
            Span::styled(
                format!(
                    " · {} {}",
                    st.entries.len(),
                    if st.entries.len() == 1 { "entry" } else { "entries" }
                ),
                t.dim(),
            ),
        ])),
        header,
    );
    if let Some(line) = st.stats.as_ref().and_then(stats_line) {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(format!("{line} "), t.faint()))).right_aligned(),
            header,
        );
    }

    if st.entries.is_empty() {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled("   nothing here yet", t.dim()))),
            list,
        );
    } else {
        let height = list.height as usize;
        let offset = st.sel.saturating_sub(height.saturating_sub(1));
        let lines: Vec<Line> = st
            .entries
            .iter()
            .enumerate()
            .skip(offset)
            .take(height)
            .map(|(i, e)| {
                let selected = i == st.sel;
                let kind_style = match e.kind.as_str() {
                    "suspended" => t.dim(),
                    "resumed" | "resumption" => t.green(),
                    _ => t.amber(),
                };
                let name = if e.branch.is_empty() {
                    e.workstream.clone()
                } else {
                    format!("{} · {}", e.workstream, e.branch)
                };
                let mut spans = vec![
                    Span::styled(if selected { " ▸ " } else { "   " }, t.accent()),
                    Span::styled(
                        e.ts.with_timezone(&chrono::Local).format("%m-%d %H:%M ").to_string(),
                        t.faint(),
                    ),
                    Span::styled(format!("{:<24}", truncate(&name, 23)), Style::default().fg(t.text)),
                    Span::styled(format!("{:<11}", e.kind), kind_style),
                    Span::styled(truncate(&e.text, 80), t.dim()),
                ];
                if selected {
                    spans = spans.into_iter().map(|s| { let st = s.style.bg(t.surface); s.style(st) }).collect();
                }
                Line::from(spans)
            })
            .collect();
        f.render_widget(Paragraph::new(lines), list);
    }

    let status_line = if st.filtering {
        Line::from(vec![
            Span::styled(" / ", t.accent()),
            Span::styled(st.filter.clone(), Style::default().fg(t.text)),
            Span::styled("▏", t.dim()),
        ])
    } else if !st.filter.is_empty() {
        Line::from(vec![
            Span::styled(" filtered: ", t.faint()),
            Span::styled(st.filter.clone(), t.dim()),
        ])
    } else {
        Line::default()
    };
    f.render_widget(Paragraph::new(status_line), status);

    let hint = Line::from(vec![
        Span::styled(" /", t.dim()),
        Span::styled(" search", t.faint()),
        Span::styled(" · j/k", t.dim()),
        Span::styled(" move", t.faint()),
        Span::styled(" · esc", t.dim()),
        Span::styled(" back", t.faint()),
    ]);
    f.render_widget(Paragraph::new(hint), hints);
}

pub(super) fn on_key(app: &mut App, key: KeyEvent) -> Result<()> {
    let View::Archive(st) = &mut app.view else { return Ok(()) };

    if st.filtering {
        match key.code {
            KeyCode::Esc => {
                st.filtering = false;
                st.filter.clear();
            }
            KeyCode::Enter => st.filtering = false,
            KeyCode::Backspace => {
                st.filter.pop();
            }
            KeyCode::Char(c) => st.filter.push(c),
            _ => return Ok(()),
        }
        // Re-query the daemon with the new filter.
        let filter = if st.filter.is_empty() { None } else { Some(st.filter.clone()) };
        if let Payload::History { entries } = app.client.request(Request::History { filter })? {
            if let View::Archive(st) = &mut app.view {
                st.entries = entries;
                st.sel = 0;
            }
        }
        return Ok(());
    }

    match key.code {
        KeyCode::Esc | KeyCode::Char('q') => app.show_board()?,
        KeyCode::Char('j') | KeyCode::Down if !st.entries.is_empty() => {
            st.sel = (st.sel + 1).min(st.entries.len() - 1);
            }
        KeyCode::Char('k') | KeyCode::Up => st.sel = st.sel.saturating_sub(1),
        KeyCode::Char('g') => st.sel = 0,
        KeyCode::Char('G') => st.sel = st.entries.len().saturating_sub(1),
        KeyCode::Char('/') => {
            st.filtering = true;
            st.filter.clear();
        }
        _ => {}
    }
    Ok(())
}
