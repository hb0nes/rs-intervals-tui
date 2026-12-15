//! Athlete-specific editing preferences. Never sent to the calendar.
use crate::data::{Planned, Run, Step};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, io, path::Path};

pub type Pins = BTreeMap<usize, usize>;

#[derive(Default, Serialize, Deserialize)]
pub struct Local {
    runs: BTreeMap<String, Correction>,
    #[serde(default)]
    links: Vec<Link>,
    #[serde(skip)]
    pub dirty: bool,
    #[serde(default)]
    pub library: Vec<crate::library::history::Entry>,
    #[serde(default)]
    templates: BTreeMap<uuid::Uuid, i64>,
}

#[derive(Serialize, Deserialize)]
struct Correction {
    event: Option<i64>,
    laps: Vec<(usize, usize)>,
    steps: Vec<Step>,
    pins: Pins,
}

use crate::{
    steps::Linked,
    workout::{PlanEvent, PlanKey},
};

#[derive(Serialize, Deserialize)]
struct Link {
    key: PlanKey,
    description: String,
    set: Linked,
}

fn identity(event: &PlanEvent) -> PlanKey {
    event.uid.map_or(event.key, PlanKey::New)
}

impl Local {
    pub fn linked(&self, event: &PlanEvent) -> Option<&Linked> {
        self.links
            .iter()
            .rev()
            .find(|l| l.key == identity(event) && l.description == event.description.trim_end())
            .map(|l| &l.set)
    }

    pub fn remember(&mut self, event: &PlanEvent, linked: Option<Linked>) {
        let key = identity(event);
        let description = event.description.trim_end();
        let before = self.links.len();
        self.links
            .retain(|l| l.key != key || l.description != description);
        self.dirty |= self.links.len() != before;
        if let Some(set) = linked {
            self.links.push(Link {
                key,
                description: description.into(),
                set,
            });
            self.dirty = true;
        }
    }

    pub fn template(&self, event: &PlanEvent) -> Option<i64> {
        let PlanKey::New(id) = identity(event) else {
            return None;
        };
        self.templates.get(&id).copied()
    }
    pub fn link_template(&mut self, key: PlanKey, template: i64) {
        if let PlanKey::New(id) = key {
            self.templates.insert(id, template);
            self.dirty = true;
        }
    }
    pub fn copy_link(&mut self, source: &PlanEvent, key: PlanKey) {
        if let Some(template) = self.template(source) {
            self.link_template(key, template);
        }
        if let Some(set) = self.linked(source).cloned() {
            self.links.push(Link {
                key,
                description: source.description.trim_end().into(),
                set,
            });
            self.dirty = true;
        }
    }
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
