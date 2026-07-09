//! Claude Code hook integration: `pensieve hook` forwards the payload Claude
//! Code writes on stdin to the daemon socket, and `pensieve install-hooks`
//! registers it in the user-level settings file. User-level hooks apply to
//! both the CLI and the Desktop app (code.claude.com/docs/en/desktop).

use crate::paths::Paths;
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::time::Duration;

/// Hook events worth a board update. Everything else is noise at 3s-poll
/// resolution.
const EVENTS: &[&str] = &["SessionStart", "UserPromptSubmit", "Stop", "Notification", "SessionEnd"];

/// Forward one hook payload from stdin to the daemon. Deliberately quiet and
/// forgiving: a hook must never block or fail a Claude Code turn, so every
/// error path is a silent success. Does not spawn the daemon — if nothing is
/// listening, nothing is tracking.
pub fn forward(paths: &Paths) -> Result<()> {
    let mut input = String::new();
    std::io::stdin()
        .take(256 * 1024)
        .read_to_string(&mut input)
        .ok();
    let Ok(event) = serde_json::from_str::<Value>(&input) else { return Ok(()) };
    send_silent(paths, &crate::proto::Request::Hook { event });
    Ok(())
}

/// Fire one request at the daemon and wait for its reply, swallowing every
/// error. Used by the forwarders (`pensieve hook`, `pensieve focus-event`) —
/// paths that must never block or fail whatever invoked them.
pub fn send_silent(paths: &Paths, req: &crate::proto::Request) {
    let Ok(stream) = std::os::unix::net::UnixStream::connect(&paths.sock) else { return };
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let Ok(mut line) = serde_json::to_string(&json!({"id": 1, "req": req})) else { return };
    line.push('\n');
    let mut w = &stream;
    if w.write_all(line.as_bytes()).is_ok() {
        // Wait for the reply so the daemon is done before the caller moves on.
        let mut reply = String::new();
        let _ = BufReader::new(&stream).read_line(&mut reply);
    }
}

/// The settings file hooks go into: `$CLAUDE_CONFIG_DIR/settings.json` or
/// `~/.claude/settings.json` — shared by the CLI and the Desktop app.
pub fn settings_path() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("CLAUDE_CONFIG_DIR") {
        return Ok(PathBuf::from(dir).join("settings.json"));
    }
    let home = dirs::home_dir().context("cannot determine home directory")?;
    Ok(home.join(".claude").join("settings.json"))
}

fn hook_command() -> Result<String> {
    let exe = std::env::current_exe().context("cannot resolve the pensieve binary path")?;
    Ok(format!("{} hook", exe.display()))
}

/// Matches our forwarder entries by binary filename — both the current
/// branding (`… /pensieve hook`) and the legacy one (`… /handoff hook`), so
/// install/uninstall also clean up entries from before the rename.
fn is_ours(hook: &Value) -> bool {
    let Some(c) = hook.get("command").and_then(Value::as_str) else { return false };
    let Some(bin) = c.trim_end().strip_suffix(" hook") else { return false };
    matches!(
        std::path::Path::new(bin.trim_end()).file_name().and_then(|n| n.to_str()),
        Some("pensieve") | Some("handoff")
    )
}

/// Register (or repoint) the forwarder for every event in `EVENTS`.
/// Non-destructive: other hooks in the file are left untouched; an existing
/// pensieve entry is updated in place, so this is idempotent and survives the
/// binary moving.
pub fn install() -> Result<()> {
    let path = settings_path()?;
    let mut root: Value = match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text)
            .with_context(|| format!("{} is not valid JSON — fix it first", path.display()))?,
        Err(_) => json!({}),
    };
    if !root.is_object() {
        anyhow::bail!("{} is not a JSON object", path.display());
    }
    let command = hook_command()?;
    let entry = json!({"hooks": [{"type": "command", "command": command}]});

    let hooks = root
        .as_object_mut()
        .unwrap()
        .entry("hooks")
        .or_insert(json!({}));
    if !hooks.is_object() {
        anyhow::bail!("\"hooks\" in {} is not an object", path.display());
    }
    for event in EVENTS {
        let matchers = hooks
            .as_object_mut()
            .unwrap()
            .entry(*event)
            .or_insert(json!([]));
        let Some(list) = matchers.as_array_mut() else {
            anyhow::bail!("hooks.{event} in {} is not an array", path.display());
        };
        // Drop any stale entries (old binary path, legacy handoff name),
        // then add ours.
        for m in list.iter_mut() {
            if let Some(inner) = m.get_mut("hooks").and_then(Value::as_array_mut) {
                inner.retain(|h| !is_ours(h));
            }
        }
        list.retain(|m| {
            m.get("hooks")
                .and_then(Value::as_array)
                .is_none_or(|inner| !inner.is_empty())
        });
        list.push(entry.clone());
        println!("hooked {event}");
    }

    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&path, serde_json::to_string_pretty(&root)? + "\n")
        .with_context(|| format!("cannot write {}", path.display()))?;
    println!("wrote {}", path.display());
    println!("applies to new Claude Code CLI and Desktop sessions.");
    Ok(())
}

/// Remove every pensieve entry; leaves the rest of the file untouched.
pub fn uninstall() -> Result<()> {
    let path = settings_path()?;
    let Ok(text) = std::fs::read_to_string(&path) else {
        println!("{} does not exist — nothing to remove", path.display());
        return Ok(());
    };
    let mut root: Value = serde_json::from_str(&text)
        .with_context(|| format!("{} is not valid JSON", path.display()))?;
    let mut removed = 0;
    if let Some(hooks) = root.get_mut("hooks").and_then(Value::as_object_mut) {
        for (_, matchers) in hooks.iter_mut() {
            if let Some(list) = matchers.as_array_mut() {
                for m in list.iter_mut() {
                    if let Some(inner) = m.get_mut("hooks").and_then(Value::as_array_mut) {
                        let before = inner.len();
                        inner.retain(|h| !is_ours(h));
                        removed += before - inner.len();
                    }
                }
                list.retain(|m| {
                    m.get("hooks")
                        .and_then(Value::as_array)
                        .is_none_or(|inner| !inner.is_empty())
                });
            }
        }
        // Drop event keys we emptied — leaving "Stop": [] behind is not the
        // reversal install-hooks promises.
        hooks.retain(|_, matchers| matchers.as_array().is_none_or(|l| !l.is_empty()));
    }
    if root.get("hooks").and_then(Value::as_object).is_some_and(|h| h.is_empty()) {
        root.as_object_mut().map(|o| o.remove("hooks"));
    }
    std::fs::write(&path, serde_json::to_string_pretty(&root)? + "\n")?;
    println!("removed {removed} pensieve hook(s) from {}", path.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ours_detection() {
        assert!(is_ours(&json!({"type":"command","command":"/usr/local/bin/pensieve hook"})));
        assert!(is_ours(&json!({"command":"/tmp/x/pensieve hook"})));
        assert!(!is_ours(&json!({"command":"pensieved"})));
        assert!(!is_ours(&json!({"command":"echo hook"})));
        assert!(!is_ours(&json!({"type":"command"})));
    }
}
