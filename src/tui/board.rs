//! Board: one row per workstream, sorted by who needs the human.

use super::{ago, state_line, truncate, App, View};
use crate::model::Status;
use crate::proto::Request;
use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

pub(super) fn draw(app: &App, f: &mut Frame) {
    let t = app.theme;
    let [header, _, list, status, hints] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(f.area());

    let rows = app.visible_rows();
    let head = Line::from(vec![
        Span::styled(" handoff", t.accent()),
        Span::styled(
            format!(
                " · {} workstream{}",
                rows.len(),
                if rows.len() == 1 { "" } else { "s" }
            ),
            t.dim(),
        ),
    ]);
    f.render_widget(Paragraph::new(head), header);

    if rows.is_empty() {
        let msg = if app.filter.is_empty() {
            "no workstreams — press n to track a tmux pane"
        } else {
            "nothing matches the filter"
        };
        let area = centered_line(list);
        f.render_widget(Paragraph::new(Line::from(Span::styled(msg, t.dim()))).centered(), area);
    } else {
        let mut lines: Vec<Line> = Vec::new();
        let visible_height = list.height as usize;
        let offset = app.sel.saturating_sub(visible_height.saturating_sub(1));
        for (i, row) in rows.iter().enumerate().skip(offset).take(visible_height) {
            let selected = i == app.sel;
            let ws = &row.ws;
            let (status, state) = state_line(row);
            let glyph = match status {
                Status::Running => Span::styled(
                    crate::theme::SPINNER[(app.tick as usize) % crate::theme::SPINNER.len()],
                    t.green(),
                ),
                Status::AwaitingInput => Span::styled("⏺", t.accent()),
                Status::Failed => Span::styled("✕", t.accent()),
                _ => Span::styled("·", t.dim()),
            };
            let state_style = match status {
                Status::Running => t.green(),
                Status::AwaitingInput | Status::Failed => Style::default().fg(t.text),
                _ => t.dim(),
            };
            let name = if ws.branch.is_empty() {
                ws.name.clone()
            } else {
                format!("{} · {}", ws.name, ws.branch)
            };
            let mut spans = vec![
                Span::styled(if selected { " ▸ " } else { "   " }, t.accent()),
                glyph,
                Span::raw(" "),
                Span::styled(format!("{:<28}", truncate(&name, 27)), if selected { t.bold() } else { Style::default().fg(t.text) }),
                Span::styled(format!("{:<8}", ws.agent_kind.label()), t.dim()),
                Span::styled(truncate(&state, 70), state_style),
            ];
            // Enforcement badge: switched away without writing a note.
            if ws.needs_note && ws.status != Status::Suspended {
                spans.push(Span::styled("  · no note", t.amber()));
            }
            if selected {
                spans = spans
                    .into_iter()
                    .map(|s| { let st = s.style.bg(t.surface); s.style(st) })
                    .collect();
            }
            lines.push(Line::from(spans));
        }
        f.render_widget(Paragraph::new(lines), list);
    }

    let status_line = if app.filtering {
        Line::from(vec![
            Span::styled(" / ", t.accent()),
            Span::styled(app.filter.clone(), Style::default().fg(t.text)),
            Span::styled("▏", t.dim()),
        ])
    } else if let Some((msg, err)) = app.flash_line() {
        Line::from(Span::styled(
            format!(" {msg}"),
            if err { t.amber() } else { t.green() },
        ))
    } else if !app.filter.is_empty() {
        Line::from(vec![
            Span::styled(" filtered: ", t.faint()),
            Span::styled(app.filter.clone(), t.dim()),
        ])
    } else {
        Line::default()
    };
    f.render_widget(Paragraph::new(status_line), status);

    f.render_widget(Paragraph::new(hint_line(app)), hints);
}

fn centered_line(area: Rect) -> Rect {
    let y = area.y + area.height / 3;
    Rect { x: area.x, y, width: area.width, height: 1 }
}

fn hint_line(app: &App) -> Line<'static> {
    let t = app.theme;
    let pairs: &[(&str, &str)] = &[
        ("enter", "open"),
        ("s", "suspend"),
        ("n", "new"),
        ("/", "filter"),
        ("A", "archive"),
        ("q", "quit"),
    ];
    let mut spans = vec![Span::raw(" ")];
    for (i, (k, v)) in pairs.iter().enumerate() {
        if i > 0 {
            spans.push(Span::styled(" · ", t.faint()));
        }
        spans.push(Span::styled((*k).to_string(), t.dim()));
        spans.push(Span::styled(format!(" {v}"), t.faint()));
    }
    Line::from(spans)
}

pub(super) fn on_key(app: &mut App, key: KeyEvent) -> Result<()> {
    if app.filtering {
        match key.code {
            KeyCode::Esc => {
                app.filtering = false;
                app.filter.clear();
            }
            KeyCode::Enter => app.filtering = false,
            KeyCode::Backspace => {
                app.filter.pop();
            }
            KeyCode::Char(c) => app.filter.push(c),
            _ => {}
        }
        app.sel = 0;
        return Ok(());
    }

    let visible = app.visible_rows();
    let count = visible.len();
    let selected = visible.get(app.sel).map(|r| (r.ws.id, r.ws.status, r.ws.name.clone()));

    match key.code {
        KeyCode::Char('q') => app.quit = true,
        KeyCode::Char('j') | KeyCode::Down if count > 0 => {
            app.sel = (app.sel + 1).min(count - 1);
            }
        KeyCode::Char('k') | KeyCode::Up => app.sel = app.sel.saturating_sub(1),
        KeyCode::Char('g') => app.sel = 0,
        KeyCode::Char('G') => app.sel = count.saturating_sub(1),
        KeyCode::Char('/') => {
            app.filtering = true;
            app.filter.clear();
        }
        KeyCode::Char('n') => {
            let candidates = match app.client.request(Request::Discover)? {
                crate::proto::Payload::Candidates { candidates } => candidates,
                _ => Vec::new(),
            };
            app.view = View::Discover(super::discover::DiscoverState::new(candidates));
        }
        KeyCode::Char('A') => {
            let entries = match app.client.request(Request::History { filter: None })? {
                crate::proto::Payload::History { entries } => entries,
                _ => Vec::new(),
            };
            let stats = match app.client.request(Request::Stats) {
                Ok(crate::proto::Payload::Stats { stats }) => Some(stats),
                _ => None,
            };
            app.view = View::Archive(super::archive::ArchiveState::new(entries, stats));
        }
        KeyCode::Char('r') => {
            app.refresh_board()?;
            app.flash("refreshed", false);
        }
        KeyCode::Char('a') => {
            if let Some((id, _, name)) = selected {
                app.client.request(Request::Archive { workstream_id: id })?;
                app.refresh_board()?;
                app.flash(format!("archived {name} — tracking it again reopens it"), false);
            }
        }
        KeyCode::Char('s') => {
            if let Some((id, _, _)) = selected {
                app.open_suspend(id, false)?;
            }
        }
        KeyCode::Enter => {
            if let Some((id, status, _)) = selected {
                if status == Status::Suspended {
                    app.open_resume(id)?;
                } else {
                    app.open_suspend(id, false)?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

/// Age display for suspended rows uses the note timestamp when present.
#[allow(dead_code)]
fn suspended_age(row: &crate::model::BoardRow) -> String {
    row.note_ts.map(ago).unwrap_or_else(|| ago(row.ws.status_since))
}
