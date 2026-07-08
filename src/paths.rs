//! Filesystem layout: everything lives under `~/.handoff/`.

use anyhow::{Context, Result};
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct Paths {
    pub dir: PathBuf,
    pub db: PathBuf,
    pub sock: PathBuf,
    pub log: PathBuf,
    pub config: PathBuf,
}

impl Paths {
    pub fn new() -> Result<Self> {
        if let Some(dir) = std::env::var_os("HANDOFF_DIR") {
            return Self::in_dir(PathBuf::from(dir));
        }
        let home = dirs::home_dir().context("cannot determine home directory")?;
        Self::in_dir(home.join(".handoff"))
    }

    pub fn in_dir(dir: PathBuf) -> Result<Self> {
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("cannot create {}", dir.display()))?;
        Ok(Paths {
            db: dir.join("handoff.db"),
            sock: dir.join("handoffd.sock"),
            log: dir.join("handoffd.log"),
            config: dir.join("config"),
            dir,
        })
    }
}
