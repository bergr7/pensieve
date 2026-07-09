//! `pensieve` — the TUI client. Connects to pensieved (starting it if needed)
//! and renders the board.

use anyhow::Result;

const HELP: &str = "\
pensieve — ready-to-resume ritual for parallel coding-agent sessions

usage: pensieve                    open the board (TUI; needs a terminal)
       pensieve install-hooks      register `pensieve hook` in ~/.claude/settings.json
       pensieve uninstall-hooks    remove those hooks again
       pensieve --version | -V     print version
       pensieve --help | -h        this text

`pensieve hook`, `focus-event` and `suspend-popup` are plumbing invoked by
Claude Code, tmux and pensieved; you never run them yourself.";

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    if let Some(arg) = args.next() {
        match arg.as_str() {
            "--version" | "-V" => {
                println!("pensieve {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--help" | "-h" | "help" => {
                println!("{HELP}");
                return Ok(());
            }
            // Invoked by Claude Code on Stop/Notification/…; forwards the
            // payload to pensieved. Must stay quiet and exit 0 no matter what.
            "hook" => {
                let paths = pensieve::paths::Paths::new()?;
                let _ = pensieve::hooks::forward(&paths);
                return Ok(());
            }
            "install-hooks" => return pensieve::hooks::install(),
            "uninstall-hooks" => return pensieve::hooks::uninstall(),
            // Invoked by tmux focus hooks (installed by pensieved); forwards
            // the focus change. Same discipline as `hook`: silent, exit 0.
            "focus-event" => {
                let pane = args.next().unwrap_or_default();
                if let Ok(paths) = pensieve::paths::Paths::new() {
                    pensieve::enforce::forward_focus(&paths, &pane);
                }
                return Ok(());
            }
            // Strict-mode interception: opened by the daemon in a tmux popup
            // over whatever the human switched to.
            "suspend-popup" => {
                let Some(ws_id) = args.next().and_then(|s| s.parse::<i64>().ok()) else {
                    eprintln!("usage: pensieve suspend-popup <workstream-id>");
                    std::process::exit(2);
                };
                let paths = pensieve::paths::Paths::new()?;
                let client = pensieve::client::Client::connect_or_spawn(&paths)?;
                return pensieve::tui::run_popup(client, ws_id);
            }
            other => {
                eprintln!("unknown argument: {other}\n{HELP}");
                std::process::exit(2);
            }
        }
    }

    if !std::io::IsTerminal::is_terminal(&std::io::stdout()) {
        anyhow::bail!("pensieve is a TUI and needs an interactive terminal");
    }

    let paths = pensieve::paths::Paths::new()?;
    let client = pensieve::client::Client::connect_or_spawn(&paths)?;
    pensieve::tui::run(client)
}
