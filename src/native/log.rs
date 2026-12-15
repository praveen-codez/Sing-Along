//! A small log at `%APPDATA%\Sing-Along\log.txt`, so problems on a PC
//! without a console (tray icon missing, startup failing) can be seen.

use std::io::Write;
use std::sync::OnceLock;
use std::time::Instant;

static START: OnceLock<Instant> = OnceLock::new();

fn path() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("APPDATA")?;
    Some(
        std::path::PathBuf::from(base)
            .join("Sing-Along")
            .join("log.txt"),
    )
}

/// Starts a fresh log for this run.
pub fn start() {
    START.get_or_init(Instant::now);
    if let Some(p) = path() {
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&p, format!("Sing-Along {}\n", env!("CARGO_PKG_VERSION")));
    }
}

pub fn log(msg: impl AsRef<str>) {
    let t = START.get_or_init(Instant::now).elapsed().as_secs_f32();
    if let Some(p) = path()
        && let Ok(mut f) = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(p)
    {
        let _ = writeln!(f, "[{t:8.3}s] {}", msg.as_ref());
    }
}
