//! `handoff` — the TUI client. Connects to handoffd (starting it if needed)
//! and renders the board.

use anyhow::Result;

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    if let Some(arg) = args.next() {
        match arg.as_str() {
            "--version" | "-V" => {
                println!("handoff {}", env!("CARGO_PKG_VERSION"));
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
            other => {
                eprintln!(
                    "unknown argument: {other}\n\
                     usage: handoff [--version | install-hooks | uninstall-hooks]"
                );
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
