//! Enforcement (SPEC §7): the ritual must be unavoidable. tmux focus hooks
//! report every focus change to the daemon via `pensieve focus-event`; when
//! the human switches away from a recently active, unsuspended workstream,
//! strict mode pops the suspend ritual over the switch (tmux display-popup)
//! and nag mode marks the row with a "no note" badge until a note is written.
//!
//! Detection is tmux-scoped: outside tmux (bare terminal tabs, IDE panes)
//! enforcement is inert and the ritual stays voluntary.

use crate::collector::{cmd_stdout, list_panes};
use crate::model::Status;
use crate::paths::Paths;
use std::path::Path;

/// Index for our tmux hook entries, so installs are idempotent and never
/// clobber hooks the user set themselves.
const HOOK_SLOT: &str = "8180";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnforceMode {
    Strict,
    Nag,
    Off,
}

#[derive(Debug, Clone, Copy)]
pub struct Config {
    pub mode: EnforceMode,
    /// A departed session only counts as "abandoned" if its window had
    /// activity within this many seconds.
    pub activity_window_secs: i64,
}

impl Default for Config {
    fn default() -> Config {
        Config { mode: EnforceMode::Strict, activity_window_secs: 300 }
    }
}

pub const DEFAULT_CONFIG: &str = "\
# pensieve configuration
#
# enforce — what happens when you switch tmux focus away from a workstream
# that was active in the last few minutes without writing a suspend note:
#   strict   intercept: the suspend ritual pops over the switch (default)
#   nag      allow the switch; the board shows a \"no note\" badge instead
#   off      no switch detection
enforce = strict

# only a session with window activity within this many seconds triggers
# enforcement — idle sessions never nag
activity_window_secs = 300
";

impl Config {
    /// Parse `key = value` lines; `#` lines are comments. Unknown keys and
    /// broken values fall back to the defaults — config must never brick
    /// the daemon.
    pub fn parse(text: &str) -> Config {
        let mut cfg = Config::default();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else { continue };
            match (key.trim(), value.trim()) {
                ("enforce", "strict") => cfg.mode = EnforceMode::Strict,
                ("enforce", "nag") => cfg.mode = EnforceMode::Nag,
                ("enforce", "off") => cfg.mode = EnforceMode::Off,
                ("activity_window_secs", v) => {
                    if let Ok(n) = v.parse::<i64>() {
                        cfg.activity_window_secs = n.max(0);
                    }
                }
                _ => {}
            }
        }
        cfg
    }

    /// Load from `<PENSIEVE_DIR>/config`, writing a commented default file on
    /// first run so the knob is discoverable.
    pub fn load(paths: &Paths) -> Config {
        match std::fs::read_to_string(&paths.config) {
            Ok(text) => Config::parse(&text),
            Err(_) => {
                let _ = std::fs::write(&paths.config, DEFAULT_CONFIG);
                Config::default()
            }
        }
    }
}

/// Remembers the previously focused pane so a focus event can be turned into
/// "the human just left pane X".
#[derive(Default)]
pub struct FocusTracker {
    last: Option<String>,
}

impl FocusTracker {
    /// Feed the newly focused pane; returns the pane that lost focus, if any.
    pub fn on_focus(&mut self, pane: &str) -> Option<String> {
        if pane.is_empty() {
            return None;
        }
        let departed = self.last.take();
        self.last = Some(pane.to_string());
        departed.filter(|d| d != pane)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Strict: pop the suspend ritual over the switch.
    Intercept,
    /// Nag: mark the board row until a note is written.
    Badge,
    Nothing,
}

/// The enforcement decision for a departed workstream pane. Suspended and
/// archived workstreams never trigger (the note was written); neither does a
/// pane with no recent activity (`age` is seconds since last activity,
/// `None` = unknown or pane gone).
pub fn should_intercept(cfg: &Config, status: Status, age: Option<i64>) -> Action {
    if matches!(status, Status::Suspended | Status::Archived) {
        return Action::Nothing;
    }
    let recent = age.is_some_and(|a| a <= cfg.activity_window_secs);
    match (cfg.mode, recent) {
        (EnforceMode::Off, _) | (_, false) => Action::Nothing,
        (EnforceMode::Strict, true) => Action::Intercept,
        (EnforceMode::Nag, true) => Action::Badge,
    }
}

/// Seconds since the pane's window last saw activity; None if the pane is
/// gone or tmux doesn't report a timestamp.
pub(crate) fn pane_activity_age(pane_id: &str) -> Option<i64> {
    let now = chrono::Utc::now().timestamp();
    list_panes()
        .into_iter()
        .find(|p| p.id == pane_id)
        .and_then(|p| p.activity)
        .map(|a| (now - a).max(0))
}

/// Install (or re-assert) the focus hooks on the running tmux server. They
/// are server state, not config, so the daemon re-asserts them periodically —
/// a restarted tmux server heals within a minute. Slot-indexed, so user hooks
/// are untouched.
pub fn install_tmux_hooks(pensieve_bin: &Path) -> bool {
    let cmd = format!("run-shell -b \"{} focus-event '#{{pane_id}}'\"", pensieve_bin.display());
    // pane-focus-in only fires with focus-events on.
    let mut ok = cmd_stdout("tmux", &["set-option", "-g", "focus-events", "on"]).is_some();
    for hook in ["pane-focus-in", "client-session-changed"] {
        ok &= cmd_stdout("tmux", &["set-hook", "-g", &format!("{hook}[{HOOK_SLOT}]"), &cmd])
            .is_some();
    }
    ok
}

/// Remove our slot from the running tmux server (mode = off).
pub fn remove_tmux_hooks() {
    for hook in ["pane-focus-in", "client-session-changed"] {
        cmd_stdout("tmux", &["set-hook", "-gu", &format!("{hook}[{HOOK_SLOT}]")]);
    }
}

/// Pop the suspend ritual over whatever the human is looking at. Best-effort:
/// display-popup needs tmux ≥ 3.2; on failure the badge still stands.
pub fn spawn_popup(pensieve_bin: &Path, ws_id: i64) {
    let Some(clients) = cmd_stdout("tmux", &["list-clients", "-F", "#{client_name}"]) else {
        return;
    };
    let Some(client) = clients.lines().next().map(str::to_string) else { return };
    let inner = format!("{} suspend-popup {}", pensieve_bin.display(), ws_id);
    let _ = std::process::Command::new("tmux")
        .args(["display-popup", "-c", &client, "-E", "-w", "80%", "-h", "75%", &inner])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

/// `pensieve focus-event <pane>`: forward a tmux focus change to the daemon.
/// Same discipline as the Claude hook forwarder — silent, exit 0 always.
pub fn forward_focus(paths: &Paths, pane: &str) {
    crate::hooks::send_silent(paths, &crate::proto::Request::Focus { pane: pane.to_string() });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_defaults_and_parse() {
        let d = Config::default();
        assert_eq!(d.mode, EnforceMode::Strict);
        assert_eq!(d.activity_window_secs, 300);

        let c = Config::parse("# comment\nenforce = nag\nactivity_window_secs = 120\n");
        assert_eq!(c.mode, EnforceMode::Nag);
        assert_eq!(c.activity_window_secs, 120);

        assert_eq!(Config::parse("enforce = off").mode, EnforceMode::Off);
        // Garbage never bricks: unknown keys/values fall back to defaults.
        let g = Config::parse("enforce = yolo\nactivity_window_secs = many\nwat\n");
        assert_eq!(g.mode, EnforceMode::Strict);
        assert_eq!(g.activity_window_secs, 300);
        assert_eq!(Config::parse("").mode, EnforceMode::Strict);
    }

    #[test]
    fn tracker_reports_departures() {
        let mut t = FocusTracker::default();
        assert_eq!(t.on_focus("%1"), None); // first focus: nothing departed
        assert_eq!(t.on_focus("%1"), None); // same pane re-reported
        assert_eq!(t.on_focus("%2"), Some("%1".into()));
        assert_eq!(t.on_focus("%3"), Some("%2".into()));
        assert_eq!(t.on_focus(""), None); // malformed event
    }

    #[test]
    fn intercept_decision_matrix() {
        let strict = Config { mode: EnforceMode::Strict, activity_window_secs: 300 };
        let nag = Config { mode: EnforceMode::Nag, ..strict };
        let off = Config { mode: EnforceMode::Off, ..strict };

        // Active + unsuspended: mode decides.
        assert_eq!(should_intercept(&strict, Status::Running, Some(10)), Action::Intercept);
        assert_eq!(should_intercept(&strict, Status::AwaitingInput, Some(299)), Action::Intercept);
        assert_eq!(should_intercept(&nag, Status::Running, Some(10)), Action::Badge);
        assert_eq!(should_intercept(&off, Status::Running, Some(10)), Action::Nothing);

        // Idle, unknown, or human-owned states never trigger.
        assert_eq!(should_intercept(&strict, Status::Running, Some(301)), Action::Nothing);
        assert_eq!(should_intercept(&strict, Status::Running, None), Action::Nothing);
        assert_eq!(should_intercept(&strict, Status::Suspended, Some(1)), Action::Nothing);
        assert_eq!(should_intercept(&strict, Status::Archived, Some(1)), Action::Nothing);
    }
}
