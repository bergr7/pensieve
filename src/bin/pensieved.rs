//! `pensieved` — the collector daemon. Runs as a user-level background
//! process; `pensieve` starts one automatically if none is listening.

use anyhow::Result;

#[tokio::main]
async fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    if let Some(arg) = args.next() {
        match arg.as_str() {
            "--version" | "-V" => {
                println!("pensieved {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            other => {
                eprintln!("unknown argument: {other}\nusage: pensieved [--version]");
                std::process::exit(2);
            }
        }
    }

    let paths = pensieve::paths::Paths::new()?;
    pensieve::daemon::run(paths).await
}
