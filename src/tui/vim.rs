//! Vim grammar for the suspend form (SPEC §6). The form opens in insert mode
//! — the ritual is about writing fast — with Esc dropping to normal mode for
//! surgery: `dd`, `o`, `ciw`, and visual select + `m` to move bullets across
//! fields (writing something in DONE and realizing it belongs in IN FLIGHT).
//! Kept deliberately small: motions, a few operators, one pending slot.

use super::editor::{BulletEditor, EditorEvent};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tui_textarea::CursorMove;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Insert,
    Normal,
    Visual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pending {
    None,
    Delete,   // d…
    Change,   // c…
    ChangeIn, // ci…
    Move,     // m…  (cross-field target)
}

pub struct Vim {
    pub mode: Mode,
    pub pending: Pending,
    /// Visual-mode anchor row (line-wise selection).
    pub anchor: usize,
}

impl Vim {
    pub fn new() -> Vim {
        Vim { mode: Mode::Insert, pending: Pending::None, anchor: 0 }
    }

    pub fn label(&self) -> &'static str {
        match self.mode {
            Mode::Insert => "insert",
            Mode::Normal => "normal",
            Mode::Visual => "visual",
        }
    }
}

pub enum Outcome {
    Consumed,
    /// Esc in normal mode: the human is backing out of the form.
    CancelView,
}

/// The `m<key>` cross-field targets: d/f/n for done / in flight / next.
fn move_target(c: char) -> Option<usize> {
    match c {
        'd' => Some(0),
        'f' | 'i' => Some(1),
        'n' => Some(2),
        _ => None,
    }
}

fn set_focus(editors: &mut [BulletEditor; 3], focus: &mut usize, to: usize) {
    editors[*focus].set_focused(false);
    *focus = to;
    editors[*focus].set_focused(true);
}

pub fn handle_key(
    vim: &mut Vim,
    editors: &mut [BulletEditor; 3],
    focus: &mut usize,
    key: KeyEvent,
) -> Outcome {
    match vim.mode {
        Mode::Insert => insert_key(vim, editors, focus, key),
        Mode::Normal | Mode::Visual => normal_key(vim, editors, focus, key),
    }
}

fn insert_key(
    vim: &mut Vim,
    editors: &mut [BulletEditor; 3],
    focus: &mut usize,
    key: KeyEvent,
) -> Outcome {
    if key.code == KeyCode::Esc {
        vim.mode = Mode::Normal;
        return Outcome::Consumed;
    }
    if let EditorEvent::ExitField = editors[*focus].on_key(key) {
        let next = (*focus + 1) % 3;
        set_focus(editors, focus, next);
    }
    Outcome::Consumed
}

fn normal_key(
    vim: &mut Vim,
    editors: &mut [BulletEditor; 3],
    focus: &mut usize,
    key: KeyEvent,
) -> Outcome {
    // A pending operator consumes the next key, whatever it is.
    if vim.pending != Pending::None {
        let pending = vim.pending;
        vim.pending = Pending::None;
        resolve_pending(vim, editors, focus, pending, key);
        return Outcome::Consumed;
    }

    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let ed = &mut editors[*focus];
    let ta = &mut ed.ta;

    match (key.code, vim.mode) {
        (KeyCode::Esc, Mode::Visual) | (KeyCode::Char('v'), Mode::Visual) => {
            ta.cancel_selection();
            vim.mode = Mode::Normal;
        }
        (KeyCode::Esc, _) => return Outcome::CancelView,

        // Motions (extend the selection in visual mode).
        (KeyCode::Char('h'), _) | (KeyCode::Left, _) => ta.move_cursor(CursorMove::Back),
        (KeyCode::Char('l'), _) | (KeyCode::Right, _) => ta.move_cursor(CursorMove::Forward),
        (KeyCode::Char('j'), _) | (KeyCode::Down, _) | (KeyCode::Enter, _) => {
            ta.move_cursor(CursorMove::Down);
            if vim.mode == Mode::Visual {
                ta.move_cursor(CursorMove::End);
            }
        }
        (KeyCode::Char('k'), _) | (KeyCode::Up, _) => {
            ta.move_cursor(CursorMove::Up);
            if vim.mode == Mode::Visual {
                ta.move_cursor(CursorMove::End);
            }
        }
        (KeyCode::Char('w'), _) => ta.move_cursor(CursorMove::WordForward),
        (KeyCode::Char('b'), _) => ta.move_cursor(CursorMove::WordBack),
        (KeyCode::Char('e'), _) => ta.move_cursor(CursorMove::WordEnd),
        (KeyCode::Char('0'), _) => ta.move_cursor(CursorMove::Head),
        (KeyCode::Char('$'), _) => ta.move_cursor(CursorMove::End),
        (KeyCode::Char('G'), _) => {
            ta.move_cursor(CursorMove::Bottom);
            if vim.mode == Mode::Visual {
                ta.move_cursor(CursorMove::End);
            }
        }

        // Visual line-wise ops.
        (KeyCode::Char('d'), Mode::Visual) | (KeyCode::Char('x'), Mode::Visual) => {
            let (a, b) = visual_rows(vim, ed);
            ed.take_lines(a, b);
            vim.mode = Mode::Normal;
        }
        (KeyCode::Char('m'), Mode::Visual) => vim.pending = Pending::Move,

        // Normal-mode operators and edits.
        (KeyCode::Char('d'), Mode::Normal) => vim.pending = Pending::Delete,
        (KeyCode::Char('c'), Mode::Normal) => vim.pending = Pending::Change,
        (KeyCode::Char('m'), Mode::Normal) => vim.pending = Pending::Move,
        (KeyCode::Char('x'), Mode::Normal) => {
            ta.delete_next_char();
        }
        (KeyCode::Char('D'), Mode::Normal) => {
            ta.delete_line_by_end();
        }
        (KeyCode::Char('C'), Mode::Normal) => {
            ta.delete_line_by_end();
            vim.mode = Mode::Insert;
        }
        (KeyCode::Char('o'), Mode::Normal) => {
            let doc_empty = ta.lines().len() == 1 && ta.lines()[0].trim().is_empty();
            if doc_empty {
                ta.move_cursor(CursorMove::Head);
                ta.delete_line_by_end();
            } else {
                ta.move_cursor(CursorMove::End);
                ta.insert_newline();
            }
            ta.insert_str("- ");
            vim.mode = Mode::Insert;
        }
        (KeyCode::Char('O'), Mode::Normal) => {
            ta.move_cursor(CursorMove::Head);
            ta.insert_newline();
            ta.move_cursor(CursorMove::Up);
            ta.insert_str("- ");
            vim.mode = Mode::Insert;
        }
        (KeyCode::Char('i'), Mode::Normal) => vim.mode = Mode::Insert,
        (KeyCode::Char('I'), Mode::Normal) => {
            let row = ta.cursor().0;
            let col = if ta.lines()[row].starts_with("- ") { 2 } else { 0 };
            ta.move_cursor(CursorMove::Jump(row as u16, col));
            vim.mode = Mode::Insert;
        }
        (KeyCode::Char('a'), Mode::Normal) => {
            ta.move_cursor(CursorMove::Forward);
            vim.mode = Mode::Insert;
        }
        (KeyCode::Char('A'), Mode::Normal) => {
            ta.move_cursor(CursorMove::End);
            vim.mode = Mode::Insert;
        }
        (KeyCode::Char('v'), Mode::Normal) | (KeyCode::Char('V'), Mode::Normal) => {
            vim.anchor = ta.cursor().0;
            ta.move_cursor(CursorMove::Head);
            ta.start_selection();
            ta.move_cursor(CursorMove::End);
            vim.mode = Mode::Visual;
        }
        (KeyCode::Char('u'), Mode::Normal) => {
            ta.undo();
        }
        (KeyCode::Char('r'), Mode::Normal) if ctrl => {
            ta.redo();
        }
        _ => {}
    }
    Outcome::Consumed
}

fn resolve_pending(
    vim: &mut Vim,
    editors: &mut [BulletEditor; 3],
    focus: &mut usize,
    pending: Pending,
    key: KeyEvent,
) {
    let KeyCode::Char(c) = key.code else { return };
    match (pending, c) {
        (Pending::Delete, 'd') => {
            let row = editors[*focus].cursor_row();
            editors[*focus].take_lines(row, row);
        }
        (Pending::Delete, 'w') => {
            editors[*focus].ta.delete_next_word();
        }
        (Pending::Change, 'w') => {
            editors[*focus].ta.delete_next_word();
            vim.mode = Mode::Insert;
        }
        (Pending::Change, 'i') => vim.pending = Pending::ChangeIn,
        (Pending::ChangeIn, 'w') if change_inner_word(&mut editors[*focus]) => {
            vim.mode = Mode::Insert;
        }
        (Pending::Move, c) => {
            if let Some(target) = move_target(c) {
                move_bullets(vim, editors, focus, target);
            } else if vim.mode == Mode::Visual {
                editors[*focus].ta.cancel_selection();
                vim.mode = Mode::Normal;
            }
        }
        _ => {}
    }
}

/// The rows a line-wise op applies to: the visual range, or just the cursor
/// row in normal mode.
fn visual_rows(vim: &Vim, ed: &BulletEditor) -> (usize, usize) {
    let cur = ed.cursor_row();
    if vim.mode == Mode::Visual {
        (vim.anchor.min(cur), vim.anchor.max(cur))
    } else {
        (cur, cur)
    }
}

/// Move the selected bullets (or the current one) into another field —
/// the `m` in "visual select + m" (SPEC §6).
fn move_bullets(vim: &mut Vim, editors: &mut [BulletEditor; 3], focus: &mut usize, target: usize) {
    let (a, b) = visual_rows(vim, &editors[*focus]);
    editors[*focus].ta.cancel_selection();
    vim.mode = Mode::Normal;
    if target == *focus {
        return;
    }
    let texts = editors[*focus].take_lines(a, b);
    if texts.is_empty() {
        return;
    }
    editors[target].push_bullets(&texts);
}

/// `ciw`: clear the word under the cursor. Word = alphanumeric or `_`, the
/// same class vim uses by default. Returns false when not on a word.
fn change_inner_word(ed: &mut BulletEditor) -> bool {
    let (row, col) = ed.ta.cursor();
    let line = ed.ta.lines()[row].clone();
    let Some((start, end)) = word_bounds(&line, col) else { return false };
    ed.ta.cancel_selection();
    ed.ta.move_cursor(CursorMove::Jump(row as u16, start as u16));
    ed.ta.start_selection();
    ed.ta.move_cursor(CursorMove::Jump(row as u16, end as u16));
    ed.ta.cut();
    true
}

/// Char-index bounds `[start, end)` of the word containing `col`.
fn word_bounds(line: &str, col: usize) -> Option<(usize, usize)> {
    let chars: Vec<char> = line.chars().collect();
    let is_word = |c: &char| c.is_alphanumeric() || *c == '_';
    if col >= chars.len() || !is_word(&chars[col]) {
        return None;
    }
    let mut start = col;
    while start > 0 && is_word(&chars[start - 1]) {
        start -= 1;
    }
    let mut end = col + 1;
    while end < chars.len() && is_word(&chars[end]) {
        end += 1;
    }
    Some((start, end))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::TRUECOLOR;
    use crossterm::event::KeyModifiers;

    fn editors(done: &[&str], flight: &[&str], next: &[&str]) -> [BulletEditor; 3] {
        let mk = |texts: &[&str]| {
            BulletEditor::new(
                &TRUECOLOR,
                "hint",
                &texts.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            )
        };
        [mk(done), mk(flight), mk(next)]
    }

    fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    fn feed(vim: &mut Vim, eds: &mut [BulletEditor; 3], focus: &mut usize, keys: &str) {
        for c in keys.chars() {
            handle_key(vim, eds, focus, key(c));
        }
    }

    #[test]
    fn esc_toggles_modes_and_bubbles_cancel() {
        let mut eds = editors(&[], &[], &[]);
        let mut vim = Vim::new();
        let mut focus = 2;
        assert_eq!(vim.mode, Mode::Insert);
        handle_key(&mut vim, &mut eds, &mut focus, KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(vim.mode, Mode::Normal);
        let out =
            handle_key(&mut vim, &mut eds, &mut focus, KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(matches!(out, Outcome::CancelView));
    }

    #[test]
    fn dd_deletes_the_current_bullet() {
        let mut eds = editors(&["first", "second", "third"], &[], &[]);
        let mut vim = Vim { mode: Mode::Normal, ..Vim::new() };
        let mut focus = 0;
        feed(&mut vim, &mut eds, &mut focus, "jdd"); // down to "second", delete it
        assert_eq!(eds[0].bullets(), vec!["first", "third"]);
        assert_eq!(vim.mode, Mode::Normal);
    }

    #[test]
    fn o_opens_a_new_bullet_in_insert_mode() {
        let mut eds = editors(&["only"], &[], &[]);
        let mut vim = Vim { mode: Mode::Normal, ..Vim::new() };
        let mut focus = 0;
        feed(&mut vim, &mut eds, &mut focus, "o");
        assert_eq!(vim.mode, Mode::Insert);
        feed(&mut vim, &mut eds, &mut focus, "new");
        assert_eq!(eds[0].bullets(), vec!["only", "new"]);
    }

    #[test]
    fn ciw_changes_the_word_under_the_cursor() {
        let mut eds = editors(&["check red CI"], &[], &[]);
        let mut vim = Vim { mode: Mode::Normal, ..Vim::new() };
        let mut focus = 0;
        // "- check red CI": move onto "red" (col 8), then ciw.
        eds[0].ta.move_cursor(CursorMove::Jump(0, 8));
        feed(&mut vim, &mut eds, &mut focus, "ciw");
        assert_eq!(vim.mode, Mode::Insert);
        feed(&mut vim, &mut eds, &mut focus, "green");
        assert_eq!(eds[0].bullets(), vec!["check green CI"]);
    }

    #[test]
    fn m_moves_the_current_bullet_across_fields() {
        let mut eds = editors(&["belongs in flight"], &[], &["run tests"]);
        let mut vim = Vim { mode: Mode::Normal, ..Vim::new() };
        let mut focus = 0;
        feed(&mut vim, &mut eds, &mut focus, "mf"); // move to IN FLIGHT
        assert!(eds[0].is_empty());
        assert_eq!(eds[1].bullets(), vec!["belongs in flight"]);
        assert_eq!(eds[2].bullets(), vec!["run tests"]); // untouched
    }

    #[test]
    fn visual_select_moves_a_range() {
        let mut eds = editors(&["keep", "move one", "move two"], &[], &[]);
        let mut vim = Vim { mode: Mode::Normal, ..Vim::new() };
        let mut focus = 0;
        feed(&mut vim, &mut eds, &mut focus, "jVjmn"); // select rows 1–2, move to NEXT
        assert_eq!(eds[0].bullets(), vec!["keep"]);
        assert_eq!(eds[2].bullets(), vec!["move one", "move two"]);
        assert_eq!(vim.mode, Mode::Normal);
    }

    #[test]
    fn visual_delete_removes_the_range() {
        let mut eds = editors(&["a", "b", "c"], &[], &[]);
        let mut vim = Vim { mode: Mode::Normal, ..Vim::new() };
        let mut focus = 0;
        feed(&mut vim, &mut eds, &mut focus, "Vjd"); // rows 0–1
        assert_eq!(eds[0].bullets(), vec!["c"]);
        assert_eq!(vim.mode, Mode::Normal);
    }

    #[test]
    fn move_to_own_field_is_a_noop() {
        let mut eds = editors(&["stay"], &[], &[]);
        let mut vim = Vim { mode: Mode::Normal, ..Vim::new() };
        let mut focus = 0;
        feed(&mut vim, &mut eds, &mut focus, "md");
        assert_eq!(eds[0].bullets(), vec!["stay"]);
    }

    #[test]
    fn undo_restores_a_deleted_bullet() {
        let mut eds = editors(&["precious"], &[], &[]);
        let mut vim = Vim { mode: Mode::Normal, ..Vim::new() };
        let mut focus = 0;
        feed(&mut vim, &mut eds, &mut focus, "dd");
        assert!(eds[0].is_empty());
        feed(&mut vim, &mut eds, &mut focus, "u");
        assert_eq!(eds[0].bullets(), vec!["precious"]);
    }

    #[test]
    fn word_bounds_finds_words() {
        assert_eq!(word_bounds("- check red CI", 8), Some((8, 11)));
        assert_eq!(word_bounds("- check red CI", 0), None); // on the dash
        assert_eq!(word_bounds("- check red CI", 1), None); // on the space
        assert_eq!(word_bounds("word", 0), Some((0, 4)));
        assert_eq!(word_bounds("", 0), None);
        assert_eq!(word_bounds("snake_case here", 3), Some((0, 10)));
    }

    #[test]
    fn take_and_push_roundtrip() {
        let mut eds = editors(&["a", "b", "c"], &[], &[]);
        let taken = eds[0].take_lines(1, 2);
        assert_eq!(taken, vec!["b", "c"]);
        assert_eq!(eds[0].bullets(), vec!["a"]);
        eds[1].push_bullets(&taken);
        assert_eq!(eds[1].bullets(), vec!["b", "c"]);
        // Taking the only line leaves an empty editor that can be refilled.
        let taken = eds[0].take_lines(0, 0);
        assert_eq!(taken, vec!["a"]);
        assert!(eds[0].is_empty());
        eds[0].push_bullets(&["back".to_string()]);
        assert_eq!(eds[0].bullets(), vec!["back"]);
    }
}
