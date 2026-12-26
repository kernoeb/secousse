//! The room the downloaded pictures take on a phone: NSH keeps up to 256 MB
//! of them, and has no setting for it in a packaged app.

use std::path::Path;
use std::{fs, io};

/// Deletes the least recently used files of `dir` once they take more than
/// `max` bytes, down to three quarters of it.
pub fn trim(dir: &Path, max: u64) -> io::Result<()> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir)?.flatten() {
        // A name with a dot is a picture being written.
        if let Ok(meta) = entry.metadata()
            && meta.is_file()
            && !entry.file_name().to_string_lossy().starts_with('.')
        {
            files.push((meta.modified()?, meta.len(), entry.path()));
        }
    }
    let mut total: u64 = files.iter().map(|(_, len, _)| len).sum();
    if total <= max {
        return Ok(());
    }
    files.sort_unstable();
    for (_, len, path) in files {
        if total <= max / 4 * 3 {
            break;
        }
        fs::remove_file(path)?;
        total -= len;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use super::*;

    #[test]
    fn the_oldest_pictures_go_first() {
        let dir = std::env::temp_dir().join(format!("secousse-pictures-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        for (age, name) in ["new", "mid", "old", "older", ".tmp"].iter().enumerate() {
            fs::write(dir.join(name), [0; 100]).unwrap();
            let at = SystemTime::now() - Duration::from_secs(60 * age as u64);
            fs::File::options().write(true).open(dir.join(name)).unwrap().set_modified(at).unwrap();
        }
        let left = || {
            let mut names: Vec<_> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            names.sort();
            names
        };
        trim(&dir, 400).unwrap();
        assert_eq!(left().len(), 5);
        trim(&dir, 300).unwrap();
        assert_eq!(left(), [".tmp", "mid", "new"]);
        fs::remove_dir_all(&dir).unwrap();
    }
}
