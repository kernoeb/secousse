//! The log, as the Tauri app's `tauri-plugin-log`: info and up (`RUST_LOG`
//! overrides it) to stderr and to a file in the platform's log folder. The
//! file starts again at 5 MB and keeps one old file beside it.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const MAX_BYTES: u64 = 5 * 1024 * 1024;
const FILE: &str = "secousse.log";
const OLD_FILE: &str = "secousse.old.log";

/// `~/Library/Logs/<id>` on macOS, a `logs` folder beside the data
/// elsewhere. With `SECOUSSE_DATA_DIR`, its `logs` folder.
pub fn dir() -> PathBuf {
    let custom = std::env::var_os(secousse_core::DATA_DIR_VAR).is_some_and(|d| !d.is_empty());
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match home {
        Some(home) if cfg!(target_os = "macos") && !custom => home.join("Library/Logs").join(secousse_core::APP_ID),
        _ => secousse_core::data_dir().join("logs"),
    }
}

pub fn init() {
    // `cargo run` only calls the components' entry, and the runners call both
    // that one, for every view they make, and the module's.
    // Android has its own log, where NSH writes ours.
    if cfg!(target_os = "android") {
        return;
    }
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(init_once);
}

fn init_once() {
    let file = Rotating::open(&dir());
    let mut builder = env_logger::Builder::new();
    builder.filter_level(log::LevelFilter::Info);
    if let Ok(spec) = std::env::var("RUST_LOG") {
        builder.parse_filters(&spec);
    }
    builder.target(env_logger::Target::Pipe(Box::new(Tee { file })));
    // A runner may have set its own logger first: keep it.
    if builder.try_init().is_err() {
        log::set_max_level(log::LevelFilter::Info);
        return;
    }
    // A packaged app's stderr goes nowhere: the file is where a crash can be read.
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log::error!("{info}");
        previous(info);
    }));
    // `tools/update-test.sh` waits for this line.
    log::info!("Secousse started");
}

/// Each line to stderr and, when it could be opened, to the file.
struct Tee {
    file: Option<Rotating>,
}

impl Write for Tee {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        // A log line that cannot be written is dropped, never an error.
        let _ = io::stderr().write_all(buf);
        if let Some(f) = &mut self.file {
            f.write(buf);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let _ = io::stderr().flush();
        if let Some(f) = &mut self.file {
            let _ = f.file.flush();
        }
        Ok(())
    }
}

struct Rotating {
    dir: PathBuf,
    file: File,
    written: u64,
}

impl Rotating {
    fn open(dir: &Path) -> Option<Rotating> {
        std::fs::create_dir_all(dir).ok()?;
        let path = dir.join(FILE);
        let file = OpenOptions::new().create(true).append(true).open(&path).ok()?;
        let written = file.metadata().map_or(0, |m| m.len());
        Some(Rotating { dir: dir.to_owned(), file, written })
    }

    fn write(&mut self, buf: &[u8]) {
        if needs_rotation(self.written, buf.len()) {
            self.rotate();
        }
        if self.file.write_all(buf).is_ok() {
            self.written += buf.len() as u64;
        }
    }

    /// The current file becomes the old one, replacing the previous old one.
    fn rotate(&mut self) {
        let path = self.dir.join(FILE);
        let _ = std::fs::rename(&path, self.dir.join(OLD_FILE));
        if let Ok(file) = OpenOptions::new().create(true).write(true).truncate(true).open(&path) {
            self.file = file;
            self.written = 0;
        }
    }
}

/// A file that holds something and would pass the cap starts again.
fn needs_rotation(written: u64, next: usize) -> bool {
    written > 0 && written + next as u64 > MAX_BYTES
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotates_past_5_mb_only() {
        assert!(!needs_rotation(0, 10 * 1024 * 1024));
        assert!(!needs_rotation(MAX_BYTES - 10, 10));
        assert!(needs_rotation(MAX_BYTES - 10, 11));
    }

    #[test]
    fn keeps_one_old_file() {
        let dir = std::env::temp_dir().join(format!("secousse-log-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut f = Rotating::open(&dir).unwrap();
        f.written = MAX_BYTES;
        f.write(b"first\n");
        f.written = MAX_BYTES;
        f.write(b"second\n");
        assert_eq!(std::fs::read_to_string(dir.join(FILE)).unwrap(), "second\n");
        assert!(std::fs::read_to_string(dir.join(OLD_FILE)).is_ok());
        let names = std::fs::read_dir(&dir).unwrap().count();
        assert_eq!(names, 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
