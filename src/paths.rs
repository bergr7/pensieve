//! Filesystem layout: everything lives under `~/.pensieve/`.

use anyhow::{Context, Result};
use std::path::PathBuf;

/// `sockaddr_un.sun_path` is 104 bytes on macOS (108 on Linux) including the
/// trailing NUL; binding a longer path fails with the opaque "path must be
/// shorter than SUN_LEN". Stay under the smaller limit with margin.
const SUN_PATH_MAX: usize = 100;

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
        if let Some(dir) = std::env::var_os("PENSIEVE_DIR") {
            return Self::in_dir(PathBuf::from(dir));
        }
        let home = dirs::home_dir().context("cannot determine home directory")?;
        Self::in_dir(home.join(".pensieve"))
    }

    pub fn in_dir(dir: PathBuf) -> Result<Self> {
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("cannot create {}", dir.display()))?;
        Ok(Paths {
            db: dir.join("pensieve.db"),
            sock: sock_path(&dir),
            log: dir.join("pensieved.log"),
            config: dir.join("config"),
            dir,
        })
    }
}

/// The socket lives next to the db — unless that path would blow the unix
/// socket limit, in which case it moves to the temp dir under a name hashed
/// from `dir`, so every process (daemon, TUI, hook) derives the same path.
fn sock_path(dir: &std::path::Path) -> PathBuf {
    let in_dir = dir.join("pensieved.sock");
    if in_dir.as_os_str().len() < SUN_PATH_MAX {
        return in_dir;
    }
    let name = format!("pensieved-{:08x}.sock", fnv1a(dir.as_os_str().as_encoded_bytes()));
    let short = std::env::temp_dir().join(&name);
    if short.as_os_str().len() < SUN_PATH_MAX {
        return short;
    }
    // $TMPDIR itself is oversized; /tmp is the last resort that always fits.
    PathBuf::from("/tmp").join(name)
}

fn fnv1a(bytes: &[u8]) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for &b in bytes {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_dir_keeps_socket_in_dir() {
        let dir = std::path::Path::new("/tmp/pensieve-test");
        assert_eq!(sock_path(dir), dir.join("pensieved.sock"));
    }

    #[test]
    fn long_dir_falls_back_to_short_stable_path() {
        let long = PathBuf::from(format!("/tmp/{}", "x".repeat(120)));
        let a = sock_path(&long);
        let b = sock_path(&long);
        assert_eq!(a, b, "fallback must be deterministic");
        assert!(a.as_os_str().len() < SUN_PATH_MAX);
        assert_ne!(a, long.join("pensieved.sock"));
    }

    #[test]
    fn distinct_long_dirs_get_distinct_sockets() {
        let a = sock_path(&PathBuf::from(format!("/tmp/{}", "a".repeat(120))));
        let b = sock_path(&PathBuf::from(format!("/tmp/{}", "b".repeat(120))));
        assert_ne!(a, b);
    }
}
