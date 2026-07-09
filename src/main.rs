//! `handoff` — the TUI client. Connects to handoffd (starting it if needed)
//! and renders the board.

use anyhow::Result;

const HELP: &str = "\
handoff — ready-to-resume ritual for parallel coding-agent sessions

usage: handoff                    open the board (TUI; needs a terminal)
       handoff install-hooks      register `handoff hook` in ~/.claude/settings.json
       handoff uninstall-hooks    remove those hooks again
       handoff --version | -V     print version
       handoff --help | -h        this text

`handoff hook`, `focus-event` and `suspend-popup` are plumbing invoked by
Claude Code, tmux and handoffd; you never run them yourself.";

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    if let Some(arg) = args.next() {
        match arg.as_str() {
            "--version" | "-V" => {
                println!("handoff {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--help" | "-h" | "help" => {
                println!("{HELP}");
                return Ok(());
            }
            // Invoked by Claude Code on Stop/Notification/…; forwards the
            // payload to handoffd. Must stay quiet and exit 0 no matter what.
            "hook" => {
                let paths = handoff::paths::Paths::new()?;
                let _ = handoff::hooks::forward(&paths);
                return Ok(());
            }
            "install-hooks" => return handoff::hooks::install(),
            "uninstall-hooks" => return handoff::hooks::uninstall(),
            // Invoked by tmux focus hooks (installed by handoffd); forwards
            // the focus change. Same discipline as `hook`: silent, exit 0.
            "focus-event" => {
                let pane = args.next().unwrap_or_default();
                if let Ok(paths) = handoff::paths::Paths::new() {
                    handoff::enforce::forward_focus(&paths, &pane);
                }
                return Ok(());
            }
            // Strict-mode interception: opened by the daemon in a tmux popup
            // over whatever the human switched to.
            "suspend-popup" => {
                let Some(ws_id) = args.next().and_then(|s| s.parse::<i64>().ok()) else {
                    eprintln!("usage: handoff suspend-popup <workstream-id>");
                    std::process::exit(2);
                };
                let paths = handoff::paths::Paths::new()?;
                let client = handoff::client::Client::connect_or_spawn(&paths)?;
                return handoff::tui::run_popup(client, ws_id);
            }
            other => {
                eprintln!("unknown argument: {other}\n{HELP}");
                std::process::exit(2);
            }
        }
    }

    if !std::io::IsTerminal::is_terminal(&std::io::stdout()) {
        anyhow::bail!("handoff is a TUI and needs an interactive terminal");
    }

    let paths = handoff::paths::Paths::new()?;
    let client = handoff::client::Client::connect_or_spawn(&paths)?;
    handoff::tui::run(client)
}
