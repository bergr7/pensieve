//! Resume view: the human's own note first (retrieval cue), raw delta after.

use super::{ago, mmss, truncate, App, View};
use crate::model::{Bullet, Detail, Field, Status};
use crate::proto::Request;
use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};
use ratatui::Frame;

pub(crate) struct ResumeState {
    pub detail: Detail,
    pub sel: usize,
    pub show_done: bool,
    /// When the view opened — reading time feeds the resumption-lag metric.
    pub opened: std::time::Instant,
}

impl ResumeState {
    pub fn new(detail: Detail) -> ResumeState {
        ResumeState { detail, sel: 0, show_done: false, opened: std::time::Instant::now() }
    }

    fn in_flight(&self) -> Vec<&Bullet> {
        self.detail
            .note
            .as_ref()
            .map(|n| n.field(Field::InFlight).collect())
            .unwrap_or_default()
    }
}

pub(super) fn draw(app: &App, f: &mut Frame) {
    let t = app.theme;
    let View::Resume(st) = &app.view else { return };
    let ws = &st.detail.workstream;
    let note = st.detail.note.as_ref();

    let next: Vec<&Bullet> = note.map(|n| n.field(Field::Next).collect()).unwrap_or_default();
    let in_flight = st.in_flight();
    let done: Vec<&Bullet> = note.map(|n| n.field(Field::Done).collect()).unwrap_or_default();

    let next_h = (next.len().max(1) + 1) as u16;
    let flight_h = in_flight.len().clamp(1, 8) as u16;
    let done_h = if st.show_done { done.len().clamp(1, 6) as u16 } else { 0 };

    let [header, _, next_label, next_area, _, delta_area, _, flight_label, flight_area, done_label, done_area, _rest, hints] =
        Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(next_h),
            Constraint::Length(1),
            Constraint::Length(6),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(flight_h),
            Constraint::Length(1),
            Constraint::Length(done_h),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .areas(f.area());

    let title = if ws.branch.is_empty() {
        ws.name.clone()
    } else {
        format!("{} · {}", ws.name, ws.branch)
    };
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(" resume", t.accent()),
            Span::styled(format!(" · {title}"), Style::default().fg(t.text)),
        ])),
        header,
    );
    if let Some(n) = note {
        let meta = format!("suspended {} ago · note took {} ", ago(n.ts), mmss(n.duration_secs.max(0) as u64));
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(meta, t.dim()))).right_aligned(),
            header,
        );
    }

    // 1. The single call to action, rendered large.
    f.render_widget(Paragraph::new(Line::from(Span::styled(" next", t.accent()))), next_label);
    let mut next_lines: Vec<Line> = Vec::new();
    match next.first() {
        Some(b) => next_lines.push(Line::from(vec![
            Span::styled("   ▸ ", t.accent()),
            Span::styled(
                b.text.clone(),
                Style::default().fg(t.text).add_modifier(Modifier::BOLD),
            ),
        ])),
        None => next_lines.push(Line::from(Span::styled("   (no next bullet)", t.dim()))),
    }
    for b in next.iter().skip(1) {
        next_lines.push(Line::from(vec![
            Span::styled("     - ", t.faint()),
            Span::styled(b.text.clone(), t.dim()),
        ]));
    }
    f.render_widget(Paragraph::new(next_lines), next_area);

    // 2. Delta since suspend.
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(t.border))
        .title(Span::styled(" since you left ", t.dim()));
    let inner = block.inner(delta_area);
    f.render_widget(block, delta_area);
    f.render_widget(Paragraph::new(delta_lines(st, &t)), inner);

    // 3. IN FLIGHT as a checklist.
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(" in flight", t.dim()),
            Span::styled(
                format!(" ({} open)", in_flight.iter().filter(|b| !b.resolved).count()),
                t.faint(),
            ),
        ])),
        flight_label,
    );
    let mut flight_lines: Vec<Line> = Vec::new();
    if in_flight.is_empty() {
        flight_lines.push(Line::from(Span::styled("   nothing was in flight", t.faint())));
    }
    for (i, b) in in_flight.iter().enumerate() {
        let selected = i == st.sel;
        let marker = Span::styled(if selected { " ▸ " } else { "   " }, t.accent());
        let (dot, style) = if b.resolved {
            (Span::styled("● ", t.green()), t.dim())
        } else {
            (Span::styled("○ ", t.dim()), Style::default().fg(t.text))
        };
        let mut spans = vec![marker, dot, Span::styled(b.text.clone(), style)];
        if selected {
            spans = spans.into_iter().map(|s| { let st = s.style.bg(t.surface); s.style(st) }).collect();
        }
        flight_lines.push(Line::from(spans));
    }
    f.render_widget(Paragraph::new(flight_lines), flight_area);

    // 4. DONE, collapsed by default.
    let done_title = if st.show_done {
        format!(" done ({})", done.len())
    } else {
        format!(" done ({}) — d to expand", done.len())
    };
    f.render_widget(Paragraph::new(Line::from(Span::styled(done_title, t.faint()))), done_label);
    if st.show_done {
        let lines: Vec<Line> = done
            .iter()
            .map(|b| {
                Line::from(vec![
                    Span::styled("   - ", t.faint()),
                    Span::styled(b.text.clone(), t.dim()),
                ])
            })
            .collect();
        f.render_widget(Paragraph::new(lines), done_area);
    }

    let mut spans = vec![
        Span::styled(" enter", t.dim()),
        Span::styled(" attach", t.faint()),
        Span::styled(" · x", t.dim()),
        Span::styled(" tick", t.faint()),
        Span::styled(" · e", t.dim()),
        Span::styled(" amend", t.faint()),
        Span::styled(" · a", t.dim()),
        Span::styled(" archive", t.faint()),
        Span::styled(" · esc", t.dim()),
        Span::styled(" back", t.faint()),
    ];
    if let Some((msg, err)) = app.flash_line() {
        spans.push(Span::styled(
            format!("   {msg}"),
            if err { t.amber() } else { t.green() },
        ));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), hints);
}

fn delta_lines(st: &ResumeState, t: &crate::theme::Theme) -> Vec<Line<'static>> {
    let live = st.detail.live.as_ref();
    let base = st.detail.at_suspend.as_ref();

    let kv = |k: &str, v: String, style: Style| -> Line<'static> {
        Line::from(vec![Span::styled(format!(" {k:<9}"), t.faint()), Span::styled(v, style)])
    };

    match live {
        Some(s) => {
            let status = match s.status {
                Status::Running => Span::styled("still running", t.green()),
                Status::AwaitingInput if !s.pane_alive => Span::styled("pane closed", t.amber()),
                Status::AwaitingInput => Span::styled("agent is waiting for you", t.amber()),
                Status::Failed => Span::styled("output looks failed", t.amber()),
                _ => Span::styled(s.status.as_str().to_string(), t.dim()),
            };
            let diff_now = s.files.shortstat.clone().unwrap_or_else(|| "clean".into());
            let diff = match base.and_then(|b| b.data.files.shortstat.clone()) {
                Some(before) if before != diff_now => format!("{before} → {diff_now}"),
                _ => diff_now,
            };
            vec![
                Line::from(vec![Span::styled(" status   ", t.faint()), status]),
                kv("command", s.last_command.clone().unwrap_or_else(|| "—".into()), Style::default().fg(t.text)),
                kv("diff", truncate(&diff, 90), Style::default().fg(t.text)),
                kv("output", truncate(s.summary.as_deref().unwrap_or("—"), 90), t.dim()),
            ]
        }
        None => vec![kv("status", "no live observation".into(), t.dim())],
    }
}

pub(super) fn on_key(app: &mut App, key: KeyEvent) -> Result<()> {
    let View::Resume(st) = &mut app.view else { return Ok(()) };
    let ws_id = st.detail.workstream.id;
    let count = st.in_flight().len();

    match key.code {
        KeyCode::Esc => app.show_board()?,
        KeyCode::Char('j') | KeyCode::Down if count > 0 => {
            st.sel = (st.sel + 1).min(count - 1);
            }
        KeyCode::Char('k') | KeyCode::Up => st.sel = st.sel.saturating_sub(1),
        KeyCode::Char('d') => st.show_done = !st.show_done,
        KeyCode::Char('x') => {
            let target = st.in_flight().get(st.sel).map(|b| (b.id, b.resolved));
            if let Some((bullet_id, resolved)) = target {
                app.client.request(Request::ResolveBullet { bullet_id, resolved: !resolved })?;
                if let View::Resume(st) = &mut app.view {
                    if let Some(n) = st.detail.note.as_mut() {
                        if let Some(b) = n.bullets.iter_mut().find(|b| b.id == bullet_id) {
                            b.resolved = !resolved;
                        }
                    }
                }
            }
        }
        KeyCode::Char('e') => {
            app.open_suspend(ws_id, true)?;
        }
        KeyCode::Char('a') => {
            app.client.request(Request::Archive { workstream_id: ws_id })?;
            app.show_board()?;
            app.flash("archived — tracking the pane again reopens it", false);
        }
        KeyCode::Enter => {
            let target = st.detail.workstream.tmux_target.clone();
            let view_secs = Some(st.opened.elapsed().as_secs() as i64);
            app.client.request(Request::MarkResumed { workstream_id: ws_id, view_secs })?;
            let attach_result = target.as_deref().map(attach_pane);
            app.show_board()?;
            match attach_result {
                Some(Ok(())) => app.flash("resumed — attached the pane", false),
                Some(Err(e)) => app.flash(format!("resumed, but could not attach: {e}"), true),
                None => app.flash("resumed (no tmux pane recorded)", true),
            }
        }
        _ => {}
    }
    Ok(())
}

/// Focus the workstream's pane. Assumes the TUI itself runs inside tmux;
/// switch-client re-points this terminal's tmux client at the target.
fn attach_pane(target: &str) -> Result<(), String> {
    if std::env::var_os("TMUX").is_none() {
        return Err("handoff is not running inside tmux".into());
    }
    for args in [
        ["select-window", "-t", target],
        ["select-pane", "-t", target],
        ["switch-client", "-t", target],
    ] {
        let out = std::process::Command::new("tmux")
            .args(args)
            .output()
            .map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
    }
    Ok(())
}
