//! Atomic, per-athlete checkpoints of accepted draft operations.
use crate::draft::{Draft, entries};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::PathBuf,
};

pub struct Checkpoint {
    path: PathBuf,
    _lock: File,
    saved: Option<u64>,
}
impl Checkpoint {
    pub fn open(dir: PathBuf, athlete: &str) -> io::Result<(Self, Draft)> {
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
        let mut draft = Draft::default();
        if previous.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'[') {
            let mut reader = serde_json::Deserializer::from_slice(&previous);
            draft.changes = entries::deserialize(&mut reader)?;
            reader.end()?;
        } else if !previous.is_empty() {
            draft = serde_json::from_slice(&previous)?;
        }
        Ok((
            Self {
                path,
                _lock: lock,
                saved: (!previous.is_empty()).then_some(0),
            },
            draft,
        ))
    }
    pub fn store(&mut self, draft: &Draft) -> io::Result<()> {
        if !draft.recoverable() {
            if self.saved.is_some() {
                fs::remove_file(&self.path)?;
                self.saved = None;
            }
        } else if self.saved != Some(draft.revision) {
            let bytes = serde_json::to_vec(draft)?;
            let mut f = tempfile::NamedTempFile::new_in(self.path.parent().unwrap())?;
            f.write_all(&bytes)?;
            f.as_file().sync_all()?;
            f.persist(&self.path)?;
            self.saved = Some(draft.revision);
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
    let at = crate::draft::At {
        date: e.day(),
        pair: 2,
    };
    changes.apply(at, &[], [(key, Some(e))]);
    changes.undo();
    c.store(&changes).unwrap();
    assert!(open("i1").is_err());
    assert!(!open("i2").unwrap().1.recoverable());
    drop(c);
    let (mut c, mut draft) = open("i1").unwrap();
    assert_eq!(draft.redo(), Some(at));
    assert!(draft.changes.contains_key(&key));
    c.store(&draft).unwrap();
    drop(c);
    let (mut c, mut draft) = open("i1").unwrap();
    assert_eq!(draft.undo(), Some(at));
    c.store(&Draft::default()).unwrap();
    drop(c);
    assert!(!open("i1").unwrap().1.recoverable());
    draft.redo();
    let old = serde_json::to_vec(&draft.changes.values().collect::<Vec<_>>()).unwrap();
    fs::write(temp.path().join("draft-i1.json"), old).unwrap();
    assert!(open("i1").unwrap().1.changes.contains_key(&key));
}
