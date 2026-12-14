//! Atomic, per-athlete checkpoints of accepted draft operations.
use crate::draft::{Change, Changes};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::PathBuf,
};

pub struct Checkpoint {
    path: PathBuf,
    _lock: File,
    previous: Vec<u8>,
}
impl Checkpoint {
    pub fn open(dir: PathBuf, athlete: &str) -> io::Result<(Self, Changes)> {
        if athlete.is_empty()
            || !athlete
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            return Err(io::Error::other("missing athlete ID"));
        }
        fs::create_dir_all(&dir)?;
        let path = dir.join(format!("draft-{athlete}.json"));
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path.with_extension("lock"))?;
        lock.try_lock()
            .map_err(|_| io::Error::other("another session owns draft recovery"))?;
        let previous = match fs::read(&path) {
            Ok(v) => v,
            Err(e) if e.kind() == io::ErrorKind::NotFound => vec![],
            Err(e) => return Err(e),
        };
        let mut changes = Changes::new();
        if !previous.is_empty() {
            for c in serde_json::from_slice::<Vec<Change>>(&previous)? {
                let key = c
                    .shown()
                    .ok_or_else(|| io::Error::other("empty draft entry"))?
                    .key;
                changes.insert(key, c);
            }
        }
        Ok((
            Self {
                path,
                _lock: lock,
                previous,
            },
            changes,
        ))
    }
    pub fn store(&mut self, changes: &Changes) -> io::Result<()> {
        if changes.is_empty() {
            if !self.previous.is_empty() {
                fs::remove_file(&self.path)?;
                self.previous.clear();
            }
            return Ok(());
        }
        let bytes = serde_json::to_vec(&changes.values().collect::<Vec<_>>())?;
        if bytes != self.previous {
            let mut f = tempfile::NamedTempFile::new_in(self.path.parent().unwrap())?;
            f.write_all(&bytes)?;
            f.as_file().sync_all()?;
            f.persist(&self.path)?;
            self.previous = bytes;
        }
        Ok(())
    }
}
#[test]
fn checkpoints_lock_isolate_and_clear() {
    use crate::{draft::tests::event, workout::PlanKey};
    let temp = tempfile::tempdir().unwrap();
    let open = |who| Checkpoint::open(temp.path().into(), who);
    let (mut c, mut changes) = open("i1").unwrap();
    let key = PlanKey::New(uuid::Uuid::new_v4());
    let mut e = event(1, 1, "Easy");
    e.key = key;
    changes.insert(
        key,
        Change {
            base: None,
            now: Some(e),
        },
    );
    c.store(&changes).unwrap();
    assert!(open("i1").is_err());
    assert!(open("i2").unwrap().1.is_empty());
    drop(c);
    let (mut c, changes) = open("i1").unwrap();
    assert!(changes.contains_key(&key));
    c.store(&Changes::new()).unwrap();
    drop(c);
    assert!(open("i1").unwrap().1.is_empty());
}
