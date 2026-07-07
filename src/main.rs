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
            other => {
                eprintln!("unknown argument: {other}\nusage: handoff [--version]");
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
