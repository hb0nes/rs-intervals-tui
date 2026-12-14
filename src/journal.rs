//! What was sent to Intervals.icu, kept so it can be taken back.

use std::{
    env, fs, io,
    io::Write,
    path::{Path, PathBuf},
};

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};

use crate::draft::Change;

const KEEP: usize = 50;

#[derive(Clone, Serialize, Deserialize)]
pub struct Entry {
    pub at: DateTime<Local>,
    /// Each with the version the server had before as `base`, and after as `now`.
    pub changes: Vec<Change>,
}

/// `$XDG_STATE_HOME/intervals-weeks/journal.jsonl`, falling back to `~/.local/state`.
pub fn path() -> Option<PathBuf> {
    let base = env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
    Some(base.join("intervals-weeks").join("journal.jsonl"))
}

/// Oldest first. Lines that cannot be read are skipped.
pub fn read(path: &Path) -> io::Result<Vec<Entry>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(err) => Err(err),
    }
}

/// Rewrites the file beside itself and renames it over, readable by its owner only.
pub fn append(path: &Path, entry: Entry) -> io::Result<()> {
    let mut entries = read(path)?;
    entries.push(entry);
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("no folder for the journal"))?;
    fs::create_dir_all(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    for entry in &entries[entries.len().saturating_sub(KEEP)..] {
        serde_json::to_writer(&mut file, entry)?;
        writeln!(file)?;
    }
    file.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draft::tests::event;

    #[test]
    fn keeps_the_last_fifty_private_and_skips_bad_lines() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state/journal.jsonl");
        assert!(read(&path).unwrap().is_empty());
        for id in 0..52 {
            let changes = vec![Change {
                base: Some(event(id, 4, "Easy 50m")),
                now: None,
            }];
            append(
                &path,
                Entry {
                    at: Local::now(),
                    changes,
                },
            )
            .unwrap();
        }
        let entries = read(&path).unwrap();
        assert_eq!(entries.len(), 50);
        let first = entries[0].changes[0].base.as_ref().unwrap();
        assert_eq!(
            (first.key, first.name.as_str()),
            (event(2, 4, "").key, "Easy 50m")
        );
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        fs::write(&path, "nonsense\n").unwrap();
        assert!(read(&path).unwrap().is_empty());
    }
}
