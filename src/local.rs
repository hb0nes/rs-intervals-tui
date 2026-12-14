//! Athlete-specific editing preferences. Never sent to the calendar.
use crate::data::{Planned, Run, Step};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, io, path::Path};

pub type Pins = BTreeMap<usize, usize>;

#[derive(Default, Serialize, Deserialize)]
pub struct Local {
    runs: BTreeMap<String, Correction>,
    #[serde(skip)]
    pub dirty: bool,
}

#[derive(Serialize, Deserialize)]
struct Correction {
    event: Option<i64>,
    laps: Vec<(usize, usize)>,
    steps: Vec<Step>,
    pins: Pins,
}

impl Local {
    pub fn load(path: &Path) -> io::Result<Self> {
        match fs::read(path) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }

    pub fn save(&mut self, path: &Path) -> io::Result<()> {
        let file = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
        serde_json::to_writer(&file, self)?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        self.dirty = false;
        Ok(())
    }

    pub fn pins(&self, pair: (Option<&Run>, Option<&Planned>)) -> Pins {
        if let (Some(r), Some(p)) = pair
            && let Some(c) = self.runs.get(&r.session.id)
            && c.pins.values().all(|&p| p <= r.laps.len())
            && c.event == r.event
            && c.steps == p.steps
            && r.laps
                .iter()
                .map(|l| (l.start, l.end))
                .eq(c.laps.iter().copied())
        {
            return c.pins.clone();
        }
        Pins::new()
    }

    pub fn correct(&mut self, r: &Run, p: &Planned, pins: Pins) {
        if pins.is_empty() {
            self.runs.remove(&r.session.id);
        } else {
            self.runs.insert(
                r.session.id.clone(),
                Correction {
                    event: r.event,
                    laps: r.laps.iter().map(|l| (l.start, l.end)).collect(),
                    steps: p.steps.clone(),
                    pins,
                },
            );
        }
        self.dirty = true;
    }
}
