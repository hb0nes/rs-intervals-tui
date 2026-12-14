//! What was sent to Intervals.icu, kept so it can be taken back.

use std::{
    env, fs, io,
    io::Write,
    path::{Path, PathBuf},
};

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};

use crate::{draft::Change, workout::PlanEvent};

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

pub fn check_athlete(athlete: &str) -> io::Result<()> {
    if athlete.is_empty()
        || !athlete
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        return Err(io::Error::other("missing athlete ID"));
    }
    Ok(())
}

pub fn for_athlete(path: &Path, athlete: &str) -> io::Result<PathBuf> {
    check_athlete(athlete)?;
    Ok(path.with_file_name(format!("journal-{athlete}.jsonl")))
}

pub fn history(path: &Path, athlete: &str, calendar: &[PlanEvent]) -> io::Result<Vec<Entry>> {
    let mut current = read(&for_athlete(path, athlete)?)?;
    if current.len() >= KEEP {
        return Ok(current);
    }
    // Old journals have no athlete field. Only show a batch when a
    // confirmed workout can still identify it on this calendar.
    let mut previous = read(path)?;
    previous.retain(|entry| {
        entry
            .changes
            .iter()
            .filter_map(|c| c.now.as_ref())
            .any(|now| {
                calendar.iter().any(|e| {
                    e.key == now.key && (e.same(now) || e.uid.is_some() && e.uid == now.uid)
                })
            })
    });
    previous.append(&mut current);
    previous.drain(..previous.len().saturating_sub(KEEP));
    Ok(previous)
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
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("no folder for the journal"))?;
    fs::create_dir_all(dir)?;
    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.with_extension("lock"))?;
    lock.lock()?;
    let mut entries = read(path)?;
    entries.push(entry);
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    for entry in &entries[entries.len().saturating_sub(KEEP)..] {
        serde_json::to_writer(&mut file, entry)?;
        writeln!(file)?;
    }
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draft::tests::event;

    #[test]
    fn history_is_scoped_and_only_includes_recognised_legacy_sends() {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("journal.jsonl");
        let a = for_athlete(&legacy, "i1").unwrap();
        let b = for_athlete(&legacy, "i2").unwrap();
        assert_ne!(a, b);
        assert!(for_athlete(&legacy, "../i2").is_err());
        let make = |id| Entry {
            at: Local::now(),
            changes: vec![Change {
                base: None,
                now: Some(event(id, 4, "Easy")),
            }],
        };
        append(&legacy, make(1)).unwrap();
        append(&legacy, make(2)).unwrap();
        append(&a, make(3)).unwrap();
        append(&b, make(4)).unwrap();
        let entries = history(&legacy, "i1", &[event(1, 4, "Easy")]).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(
            entries[0].changes[0].shown().unwrap().key,
            event(1, 4, "").key
        );
        assert_eq!(
            entries[1].changes[0].shown().unwrap().key,
            event(3, 4, "").key
        );
        assert_eq!(history(&legacy, "i2", &[]).unwrap().len(), 1);
        assert_eq!(read(&legacy).unwrap().len(), 2);
    }

    #[test]
    fn concurrent_appends_keep_all_sends() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("journal.jsonl");
        std::thread::scope(|s| {
            for _ in 0..6 {
                s.spawn(|| {
                    append(
                        &path,
                        Entry {
                            at: Local::now(),
                            changes: vec![],
                        },
                    )
                    .unwrap()
                });
            }
        });
        assert_eq!(read(&path).unwrap().len(), 6);
    }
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
