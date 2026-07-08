//! A bullet-disciplined field editor on top of tui-textarea. Every line is a
//! `- ` bullet; Enter opens a new bullet; Enter on an empty bullet exits the
//! field. Bullets are atomic records, never a prose blob.

use crate::theme::Theme;
use crossterm::event::KeyEvent;
use ratatui::style::{Modifier, Style};
use tui_textarea::{CursorMove, TextArea};

pub enum EditorEvent {
    Handled,
    ExitField,
}

pub struct BulletEditor {
    pub ta: TextArea<'static>,
}

/// "- check CI" → "check CI"; tolerant of missing/extra dashes.
pub fn strip_bullet(line: &str) -> String {
    let t = line.trim();
    t.strip_prefix("- ")
        .or_else(|| t.strip_prefix('-'))
        .unwrap_or(t)
        .trim()
        .to_string()
}

impl BulletEditor {
    pub fn new(theme: &Theme, placeholder: &str, prefill: &[String]) -> BulletEditor {
        let lines: Vec<String> = prefill.iter().map(|t| format!("- {t}")).collect();
        let mut ta = if lines.is_empty() {
            TextArea::default()
        } else {
            TextArea::from(lines)
        };
        ta.set_style(Style::default().fg(theme.text));
        ta.set_cursor_line_style(Style::default());
        ta.set_placeholder_text(placeholder);
        ta.set_placeholder_style(Style::default().fg(theme.text_faint));
        ta.set_selection_style(Style::default().bg(theme.border));
        let mut ed = BulletEditor { ta };
        ed.set_focused(false);
        ed
    }

    pub fn set_focused(&mut self, focused: bool) {
        if focused {
            self.ta
                .set_cursor_style(Style::default().add_modifier(Modifier::REVERSED));
        } else {
            self.ta.set_cursor_style(Style::default());
        }
    }

    pub fn is_empty(&self) -> bool {
        self.bullets().is_empty()
    }

    pub fn bullets(&self) -> Vec<String> {
        self.ta
            .lines()
            .iter()
            .map(|l| strip_bullet(l))
            .filter(|l| !l.is_empty())
            .collect()
    }

    pub fn first_bullet(&self) -> Option<String> {
        self.bullets().into_iter().next()
    }

    pub fn line_count(&self) -> usize {
        self.ta.lines().len()
    }

    pub fn cursor_row(&self) -> usize {
        self.ta.cursor().0
    }

    /// Remove rows `start..=end` (vim `dd` / visual delete / cross-field
    /// move) and return their bullet texts. One edit, so `u` undoes it whole.
    pub fn take_lines(&mut self, start: usize, end: usize) -> Vec<String> {
        let total = self.ta.lines().len();
        let end = end.min(total.saturating_sub(1));
        let start = start.min(end);
        let texts: Vec<String> = self.ta.lines()[start..=end]
            .iter()
            .map(|l| strip_bullet(l))
            .filter(|t| !t.is_empty())
            .collect();
        self.ta.cancel_selection();
        self.ta.move_cursor(CursorMove::Jump(start as u16, 0));
        self.ta.start_selection();
        if end + 1 < total {
            self.ta.move_cursor(CursorMove::Jump((end + 1) as u16, 0));
        } else {
            self.ta.move_cursor(CursorMove::Jump(end as u16, u16::MAX));
        }
        self.ta.cut();
        texts
    }

    /// Append bullets at the bottom of the field (target side of a
    /// cross-field move).
    pub fn push_bullets(&mut self, texts: &[String]) {
        self.ta.cancel_selection();
        self.ta.move_cursor(CursorMove::Bottom);
        self.ta.move_cursor(CursorMove::End);
        for t in texts {
            let doc_empty =
                self.ta.lines().len() == 1 && self.ta.lines()[0].trim().is_empty();
            if doc_empty {
                self.ta.move_cursor(CursorMove::Head);
                self.ta.delete_line_by_end();
            } else {
                self.ta.insert_newline();
            }
            self.ta.insert_str(format!("- {t}"));
        }
    }

    pub fn on_key(&mut self, key: KeyEvent) -> EditorEvent {
        use crossterm::event::KeyCode;
        match key.code {
            KeyCode::Enter => {
                let row = self.ta.cursor().0;
                let current = self.ta.lines().get(row).cloned().unwrap_or_default();
                if strip_bullet(&current).is_empty() {
                    EditorEvent::ExitField
                } else {
                    self.ta.insert_newline();
                    self.ta.insert_str("- ");
                    EditorEvent::Handled
                }
            }
            KeyCode::Char(_) => {
                // First keystroke into an empty field opens the first bullet.
                if self.ta.lines().len() == 1 && self.ta.lines()[0].is_empty() {
                    self.ta.insert_str("- ");
                }
                self.ta.input(key);
                EditorEvent::Handled
            }
            _ => {
                self.ta.input(key);
                EditorEvent::Handled
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_bullet_variants() {
        assert_eq!(strip_bullet("- check CI"), "check CI");
        assert_eq!(strip_bullet("-check CI"), "check CI");
        assert_eq!(strip_bullet("check CI"), "check CI");
        assert_eq!(strip_bullet("  - check CI  "), "check CI");
        assert_eq!(strip_bullet("- "), "");
        assert_eq!(strip_bullet(""), "");
    }

    #[test]
    fn bullets_skip_empty_lines() {
        let theme = crate::theme::TRUECOLOR;
        let ed = BulletEditor::new(
            &theme,
            "hint",
            &["first".to_string(), "".to_string(), "second".to_string()],
        );
        assert_eq!(ed.bullets(), vec!["first", "second"]);
        assert_eq!(ed.first_bullet().as_deref(), Some("first"));
    }

    #[test]
    fn empty_editor_reports_empty() {
        let theme = crate::theme::TRUECOLOR;
        let ed = BulletEditor::new(&theme, "hint", &[]);
        assert!(ed.is_empty());
        assert_eq!(ed.first_bullet(), None);
    }
}
