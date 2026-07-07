//! A bullet-disciplined field editor on top of tui-textarea. Every line is a
//! `- ` bullet; Enter opens a new bullet; Enter on an empty bullet exits the
//! field. Bullets are atomic records, never a prose blob.

use crate::theme::Theme;
use crossterm::event::KeyEvent;
use ratatui::style::{Modifier, Style};
use tui_textarea::TextArea;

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
