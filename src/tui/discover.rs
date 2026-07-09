//! Discover: pick a live tmux pane to track as a workstream.

use super::{truncate, App, View};
use crate::model::Candidate;
use crate::proto::{Payload, Request};
use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

pub(crate) struct DiscoverState {
    pub candidates: Vec<Candidate>,
    pub sel: usize,
}

impl DiscoverState {
    pub fn new(candidates: Vec<Candidate>) -> DiscoverState {
        DiscoverState { candidates, sel: 0 }
    }
}

pub(super) fn draw(app: &App, f: &mut Frame) {
    let t = app.theme;
    let View::Discover(st) = &app.view else { return };

    let [header, _, list, _rest, hints] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(0),
        Constraint::Length(1),
    ])
    .areas(f.area());

    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(" track a session", t.accent()),
            Span::styled(
                format!(" · {} untracked", st.candidates.len()),
                t.dim(),
            ),
        ])),
        header,
    );

    if st.candidates.is_empty() {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "   nothing untracked — no recent claude sessions, no tmux panes",
                t.dim(),
            ))),
            list,
        );
    } else {
        let lines: Vec<Line> = st
            .candidates
            .iter()
            .enumerate()
            .take(list.height as usize)
            .map(|(i, c)| {
                let selected = i == st.sel;
                let name = if c.branch.is_empty() {
                    c.name.clone()
                } else {
                    format!("{} · {}", c.name, c.branch)
                };
                let mut spans = vec![
                    Span::styled(if selected { " ▸ " } else { "   " }, t.accent()),
                    Span::styled(format!("{:<26}", truncate(&name, 25)), if selected { t.bold() } else { Style::default().fg(t.text) }),
                    Span::styled(format!("{:<8}", c.agent_kind.label()), t.dim()),
                    Span::styled(format!("{:<22}", truncate(&c.display, 21)), t.dim()),
                    Span::styled(truncate(&c.command, 30), t.faint()),
                ];
                if selected {
                    spans = spans.into_iter().map(|s| { let st = s.style.bg(t.surface); s.style(st) }).collect();
                }
                Line::from(spans)
            })
            .collect();
        f.render_widget(Paragraph::new(lines), list);
    }

    let hint = Line::from(vec![
        Span::styled(" enter", t.dim()),
        Span::styled(" track", t.faint()),
        Span::styled(" · j/k", t.dim()),
        Span::styled(" move", t.faint()),
        Span::styled(" · esc", t.dim()),
        Span::styled(" back", t.faint()),
    ]);
    f.render_widget(Paragraph::new(hint), hints);
}

pub(super) fn on_key(app: &mut App, key: KeyEvent) -> Result<()> {
    let View::Discover(st) = &mut app.view else { return Ok(()) };
    match key.code {
        KeyCode::Esc => app.show_board()?,
        KeyCode::Char('j') | KeyCode::Down if !st.candidates.is_empty() => {
            st.sel = (st.sel + 1).min(st.candidates.len() - 1);
            }
        KeyCode::Char('k') | KeyCode::Up => st.sel = st.sel.saturating_sub(1),
        KeyCode::Enter => {
            if let Some(c) = st.candidates.get(st.sel).cloned() {
                let name = c.name.clone();
                let reply = app.client.request(Request::Track { candidate: c })?;
                app.show_board()?;
                if matches!(reply, Payload::Tracked { rebound: true }) {
                    // One workstream per repo+branch: the previous session
                    // binding was just replaced — say so instead of hiding it.
                    app.flash(
                        format!("{name} was already tracked — rebound to the selected session"),
                        true,
                    );
                } else {
                    app.flash(format!("tracking {name}"), false);
                }
            }
        }
        _ => {}
    }
    Ok(())
}
