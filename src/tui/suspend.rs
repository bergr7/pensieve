//! The suspend ritual. Machine-observable state is auto-filled and read-only;
//! the human writes only DONE / IN FLIGHT / NEXT. NEXT is the one hard gate.

use super::editor::BulletEditor;
use super::vim::{self, Mode, Pending, Vim};
use super::{mmss, truncate, App, View};
use crate::model::{next_starts_well, Detail, Field, NewBullet, SnapData, Status};
use crate::proto::Request;
use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};
use ratatui::Frame;
use std::collections::HashMap;
use std::time::Instant;

const FIELDS: [Field; 3] = [Field::Done, Field::InFlight, Field::Next];

pub(crate) struct SuspendState {
    pub ws_id: i64,
    pub title: String,
    pub live: Option<SnapData>,
    pub editors: [BulletEditor; 3],
    pub focus: usize,
    pub started: Instant,
    pub carry_ids: HashMap<String, i64>,
    pub error: Option<String>,
    pub vim: Vim,
    /// Bullets as prefilled, to tell an untouched form from an unsaved draft.
    pub initial: [Vec<String>; 3],
    /// Esc on a modified form warns once; the second Esc discards.
    pub confirm_discard: bool,
}

impl SuspendState {
    pub fn new(detail: Detail, theme: &crate::theme::Theme, amend: bool) -> SuspendState {
        let ws = &detail.workstream;
        let title = if ws.branch.is_empty() {
            ws.name.clone()
        } else {
            format!("{} · {}", ws.name, ws.branch)
        };

        let mut carry_ids = HashMap::new();
        let mut in_flight_prefill: Vec<String> = Vec::new();
        for b in &detail.carry {
            carry_ids.insert(b.text.clone(), b.id);
            in_flight_prefill.push(b.text.clone());
        }
        let (done_prefill, next_prefill) = if amend {
            match &detail.note {
                Some(n) => (
                    n.field(Field::Done).map(|b| b.text.clone()).collect::<Vec<_>>(),
                    n.field(Field::Next).map(|b| b.text.clone()).collect::<Vec<_>>(),
                ),
                None => (Vec::new(), Vec::new()),
            }
        } else {
            (Vec::new(), Vec::new())
        };

        let mut editors = [
            BulletEditor::new(theme, "last thing completed (optional)", &done_prefill),
            BulletEditor::new(
                theme,
                "open decisions, things only in your head (optional)",
                &in_flight_prefill,
            ),
            BulletEditor::new(theme, "the very first step on return (required)", &next_prefill),
        ];
        let focus = 2; // NEXT carries the mechanism; start there
        editors[focus].set_focused(true);
        let initial = [editors[0].bullets(), editors[1].bullets(), editors[2].bullets()];

        SuspendState {
            ws_id: detail.workstream.id,
            title,
            live: detail.live,
            editors,
            focus,
            started: Instant::now(),
            carry_ids,
            error: None,
            vim: Vim::new(),
            initial,
            confirm_discard: false,
        }
    }

    fn set_focus(&mut self, idx: usize) {
        // A field switch always drops back out of visual mode.
        if self.vim.mode == Mode::Visual {
            self.editors[self.focus].ta.cancel_selection();
            self.vim.mode = Mode::Normal;
        }
        self.vim.pending = Pending::None;
        self.editors[self.focus].set_focused(false);
        self.focus = idx;
        self.editors[self.focus].set_focused(true);
    }

    fn all_empty(&self) -> bool {
        self.editors.iter().all(|e| e.is_empty())
    }

    /// Has the human typed anything the note doesn't already hold?
    fn modified(&self) -> bool {
        (0..3).any(|i| self.editors[i].bullets() != self.initial[i])
    }

    fn bullets(&self) -> Vec<NewBullet> {
        let mut out = Vec::new();
        for (i, field) in FIELDS.iter().enumerate() {
            for text in self.editors[i].bullets() {
                let carried_from = if *field == Field::InFlight {
                    self.carry_ids.get(&text).copied()
                } else {
                    None
                };
                out.push(NewBullet { field: *field, text, carried_from });
            }
        }
        out
    }
}

pub(super) fn draw(app: &App, f: &mut Frame) {
    let t = app.theme;
    let View::Suspend(st) = &app.view else { return };

    let done_h = st.editors[0].line_count().clamp(1, 4) as u16;
    let flight_h = st.editors[1].line_count().clamp(1, 5) as u16;
    let next_h = (st.editors[2].line_count().clamp(1, 5) + 2) as u16;

    let [header, _, agent, _, done_label, done_area, _, flight_label, flight_area, _, next_area, nudge, _rest, hints] =
        Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(6),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(done_h),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(flight_h),
            Constraint::Length(1),
            Constraint::Length(next_h),
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .areas(f.area());

    // Header: what this is + the live timer (permission, not pressure).
    let elapsed = st.started.elapsed().as_secs();
    let timer_style = if elapsed < 60 { t.green() } else { t.amber() };
    let left = Line::from(vec![
        Span::styled(" suspend", t.accent()),
        Span::styled(format!(" · {}", st.title), Style::default().fg(t.text)),
    ]);
    f.render_widget(Paragraph::new(left), header);
    let timer = Line::from(Span::styled(format!("{} ", mmss(elapsed)), timer_style)).right_aligned();
    f.render_widget(Paragraph::new(timer), header);

    draw_agent_block(f, agent, &t, st.live.as_ref());

    let label = |text: &str, focused: bool| -> Line<'static> {
        Line::from(Span::styled(
            format!(" {text}"),
            if focused { t.bold() } else { t.dim() },
        ))
    };
    f.render_widget(Paragraph::new(label("done", st.focus == 0)), done_label);
    f.render_widget(&st.editors[0].ta, indent(done_area));
    f.render_widget(Paragraph::new(label("in flight", st.focus == 1)), flight_label);
    f.render_widget(&st.editors[1].ta, indent(flight_area));

    // NEXT is the one field that matters: accent chrome, always bordered.
    let next_focused = st.focus == 2;
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(if next_focused { t.accent() } else { Style::default().fg(t.accent_dim) })
        .title(Span::styled(" next — first action on return ", if next_focused { t.accent() } else { Style::default().fg(t.accent_dim) }));
    let inner = block.inner(next_area);
    f.render_widget(block, next_area);
    f.render_widget(&st.editors[2].ta, inner);

    // Quality nudge / validation error line: signal, never block.
    let nudge_line = if let Some(err) = &st.error {
        Line::from(Span::styled(format!(" {err}"), t.amber()))
    } else {
        match st.editors[2].first_bullet() {
            Some(first) if !next_starts_well(&first) => Line::from(Span::styled(
                " nudge: start with an imperative verb or a condition — check, run, fix, if…",
                t.amber(),
            )),
            _ => Line::default(),
        }
    };
    f.render_widget(Paragraph::new(nudge_line), nudge);

    let field_name = ["done", "in flight", "next"][st.focus];
    let pairs: &[(&str, &str)] = if st.vim.pending == Pending::Move {
        &[("d", "→ done"), ("f", "→ in flight"), ("n", "→ next"), ("esc", "keep")]
    } else {
        match st.vim.mode {
            Mode::Insert => &[
                ("tab", "field"),
                ("enter", "bullet"),
                ("esc", "normal"),
                ("ctrl-s", "save & suspend"),
            ],
            Mode::Normal => &[
                ("i", "insert"),
                ("dd", "delete"),
                ("o", "bullet"),
                ("v", "select"),
                ("m", "move"),
                ("ctrl-s", "save & suspend"),
                ("esc", "cancel"),
            ],
            Mode::Visual => &[("j/k", "extend"), ("d", "delete"), ("m", "move"), ("esc", "back")],
        }
    };
    let mut left_hints = vec![Span::raw(" ")];
    for (i, (k, v)) in pairs.iter().enumerate() {
        if i > 0 {
            left_hints.push(Span::styled(" · ", t.faint()));
        }
        left_hints.push(Span::styled((*k).to_string(), t.dim()));
        left_hints.push(Span::styled(format!(" {v}"), t.faint()));
    }
    f.render_widget(Paragraph::new(Line::from(left_hints)), hints);
    // The mode marker: red only when out of the default typing mode.
    let mode_style = match st.vim.mode {
        Mode::Insert => t.faint(),
        Mode::Normal | Mode::Visual => t.accent(),
    };
    let right = Line::from(vec![
        Span::styled(st.vim.label().to_string(), mode_style),
        Span::styled(format!(" · {field_name} "), t.faint()),
    ])
    .right_aligned();
    f.render_widget(Paragraph::new(right), hints);
}

fn indent(area: Rect) -> Rect {
    Rect {
        x: area.x + 3,
        width: area.width.saturating_sub(3),
        ..area
    }
}

fn draw_agent_block(f: &mut Frame, area: Rect, t: &crate::theme::Theme, live: Option<&SnapData>) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(t.border))
        .title(Span::styled(" agent state ", t.dim()));
    let inner = block.inner(area);
    f.render_widget(block, area);

    let kv = |k: &str, v: String, style: Style| -> Line<'static> {
        Line::from(vec![
            Span::styled(format!(" {k:<9}"), t.faint()),
            Span::styled(v, style),
        ])
    };
    let lines = match live {
        Some(s) => {
            let status = match s.status {
                Status::Running => Span::styled("running", t.green()),
                Status::AwaitingInput => Span::styled("awaiting input", t.amber()),
                Status::Failed => Span::styled("looks failed", t.amber()),
                _ => Span::styled(s.status.as_str().to_string(), t.dim()),
            };
            let files = match (&s.files.shortstat, s.files.files.len()) {
                (Some(stat), _) => stat.clone(),
                (None, 0) => "clean".into(),
                (None, n) => format!("{n} changed"),
            };
            vec![
                Line::from(vec![Span::styled(" status   ", t.faint()), status]),
                kv("command", s.last_command.clone().unwrap_or_else(|| "—".into()), Style::default().fg(t.text)),
                kv("files", truncate(&files, 90), Style::default().fg(t.text)),
                kv("output", truncate(s.summary.as_deref().unwrap_or("—"), 90), t.dim()),
            ]
        }
        None => vec![kv("status", "no live observation".into(), t.dim())],
    };
    f.render_widget(Paragraph::new(lines), inner);
}

pub(super) fn on_key(app: &mut App, key: KeyEvent) -> Result<()> {
    let View::Suspend(st) = &mut app.view else { return Ok(()) };

    let is_save = (key.code == KeyCode::Char('s') && key.modifiers.contains(KeyModifiers::CONTROL))
        || (key.code == KeyCode::Char('\u{13}')); // some terminals deliver ^S as the raw control char

    if is_save {
        // Strict-mode escape hatch (SPEC §7): ctrl-s with a held modifier on
        // an empty form skips the ritual — logged, never hidden.
        if key.modifiers.contains(KeyModifiers::ALT) && st.all_empty() {
            let ws_id = st.ws_id;
            let _ = app.client.request(Request::Skip { workstream_id: ws_id });
            return leave(app, Some("skipped without a note — logged"));
        }
        if st.editors[2].is_empty() {
            st.error = Some("NEXT is required — write the very first step, then ctrl-s".into());
            st.set_focus(2);
            return Ok(());
        }
        let ws_id = st.ws_id;
        let duration_secs = st.started.elapsed().as_secs() as i64;
        let bullets = st.bullets();
        match app.client.request(Request::Suspend { workstream_id: ws_id, duration_secs, bullets }) {
            Ok(_) => {
                let took = mmss(duration_secs as u64);
                return leave(app, Some(&format!("suspended · note took {took}")));
            }
            Err(e) => {
                if let View::Suspend(st) = &mut app.view {
                    st.error = Some(e.to_string());
                }
            }
        }
        return Ok(());
    }

    match key.code {
        KeyCode::Tab => {
            st.confirm_discard = false;
            let next = (st.focus + 1) % 3;
            st.set_focus(next);
        }
        KeyCode::BackTab => {
            st.confirm_discard = false;
            let prev = (st.focus + 2) % 3;
            st.set_focus(prev);
        }
        _ => {
            st.error = None;
            match vim::handle_key(&mut st.vim, &mut st.editors, &mut st.focus, key) {
                vim::Outcome::Consumed => {
                    st.confirm_discard = false;
                }
                vim::Outcome::CancelView => {
                    // Anything typed is only persisted by ctrl-s — never let
                    // one Esc silently eat a draft.
                    if st.modified() && !st.confirm_discard {
                        st.confirm_discard = true;
                        st.error =
                            Some("unsaved bullets — ctrl-s saves the note · esc again discards".into());
                        return Ok(());
                    }
                    // Backing out of an enforced popup is a skip; backing out
                    // of a voluntary suspend is just a cancel.
                    if app.standalone {
                        let ws_id = st.ws_id;
                        let _ = app.client.request(Request::Skip { workstream_id: ws_id });
                    }
                    return leave(app, None);
                }
            }
        }
    }
    Ok(())
}

/// Close the suspend view: quit in popup mode, back to the board otherwise.
fn leave(app: &mut App, flash: Option<&str>) -> Result<()> {
    if app.standalone {
        app.quit = true;
        return Ok(());
    }
    app.show_board()?;
    if let Some(msg) = flash {
        app.flash(msg.to_string(), false);
    }
    Ok(())
}
