//! Local history contains only operations confirmed by the library.
use super::{
    manage::{Change, Item},
    *,
};
use crate::ui;
use anyhow::{Context, Result, ensure};
use std::collections::BTreeSet;

pub type Record = (Item, Option<PlanEvent>);

#[derive(Serialize, Deserialize)]
pub struct Entry {
    at: chrono::DateTime<chrono::Local>,
    pub records: Vec<Record>,
}

impl View {
    pub fn remember_library(&mut self, records: Vec<Record>) {
        if records.is_empty() {
            return;
        }
        self.local.library.insert(
            0,
            Entry {
                at: chrono::Local::now(),
                records,
            },
        );
        self.local.library.truncate(50);
        self.local.dirty = true;
    }
}

pub fn replacement(library: &[Folder], save: &Saving) -> Option<Change> {
    let Place::Over(id) = save.place else {
        return None;
    };
    library.iter().filter(|f| !f.plan).find_map(|f| {
        let old = f.workouts.iter().find(|e| e.key == PlanKey::Sent(id))?;
        let item = Item {
            folder: f.id,
            name: f.name.clone(),
            event: old.clone(),
        };
        let mut new = save.event.clone();
        new.key = old.key;
        new.start = old.start;
        Some(Change::Update(vec![(item, new)]))
    })
}

pub fn check_restore(items: &[Item], folders: &[Folder]) -> Result<()> {
    ensure!(!items.is_empty(), "Select at least one template");
    let mut names = BTreeSet::new();
    for item in items {
        let f = folders
            .iter()
            .find(|f| !f.plan && f.id == item.folder)
            .context("Original folder is missing")?;
        ensure!(
            names.insert((f.id, &item.event.name))
                && !f
                    .workouts
                    .iter()
                    .any(|e| e.key == item.event.key || e.name == item.event.name),
            "{} already exists in {}",
            item.event.name,
            f.name
        );
    }
    Ok(())
}

#[derive(Default)]
pub struct Browser {
    entry: usize,
    at: usize,
    excluded: BTreeSet<usize>,
    preview: Preview,
    confirm: bool,
    problem: Option<String>,
}

pub enum Action {
    Close,
    Stay,
    Send(Change),
}

impl Browser {
    fn reversal(&self, entry: &Entry, folders: &[Folder]) -> Result<Change> {
        let mut edits = vec![];
        let mut restore = vec![];
        for (i, (old, after)) in entry.records.iter().enumerate() {
            if self.excluded.contains(&i) {
                continue;
            }
            if let Some(after) = after {
                let current = folders
                    .iter()
                    .find(|f| !f.plan && f.id == old.folder)
                    .and_then(|f| f.workouts.iter().find(|e| e.key == old.event.key))
                    .filter(|e| e.same_workout(after))
                    .with_context(|| {
                        format!("{} changed or missing · skip it or reload", after.name)
                    })?;
                let item = Item {
                    event: current.clone(),
                    ..old.clone()
                };
                let mut target = old.event.clone();
                target.start = current.start;
                edits.push((item, target));
            } else {
                restore.push(old.clone());
            }
        }
        if restore.is_empty() {
            ensure!(!edits.is_empty(), "Select at least one template");
            Ok(Change::Update(edits))
        } else {
            ensure!(
                edits.is_empty(),
                "Mixed changes cannot be restored together"
            );
            check_restore(&restore, folders)?;
            Ok(Change::Restore(restore))
        }
    }

    pub fn press(&mut self, key: KeyEvent, entries: &[Entry], folders: &[Folder]) -> Action {
        if BACK.matches(key) || STOP.matches(key) || CLOSE.matches(key) {
            if self.confirm {
                self.confirm = false;
                return Action::Stay;
            }
            return Action::Close;
        }
        let entry = &entries[self.entry];
        if OPEN.matches(key) {
            match self.reversal(entry, folders) {
                Ok(change) if self.confirm => return Action::Send(change),
                Ok(_) => {
                    self.problem = None;
                    self.confirm = true;
                }
                Err(e) => {
                    self.problem = Some(e.to_string());
                    self.confirm = false;
                }
            }
        } else if !self.confirm && !self.preview.scroll(key) {
            let code = crate::planner::letter(key.code);
            let n = entry.records.len();
            self.problem = None;
            if matches!(code, keys::LEFT | keys::RIGHT) {
                let step = if code == keys::LEFT {
                    1
                } else {
                    entries.len() - 1
                };
                *self = Self {
                    entry: (self.entry + step) % entries.len(),
                    ..Self::default()
                };
            } else if matches!(code, keys::ROW_UP | keys::ROW_DOWN) {
                self.at = (self.at + if code == keys::ROW_DOWN { 1 } else { n - 1 }) % n;
                self.preview.reset();
            } else if LIB_MARK.matches(key) && !self.excluded.insert(self.at) {
                self.excluded.remove(&self.at);
            }
        }
        Action::Stay
    }

    pub fn footer(&self) -> String {
        if let Some(e) = &self.problem {
            return e.clone();
        }
        if self.confirm {
            return format!("{OPEN} confirm restore to library · {BACK} back");
        }
        format!(
            "{LEFT}/{RIGHT} older/newer · {ROW_DOWN}/{ROW_UP} inspect · {LIB_MARK} toggle · {BACK} back"
        )
    }

    pub fn draw(&self, entries: &[Entry], buf: &mut Buffer, area: Rect) {
        let e = &entries[self.entry];
        let n = e.records.len();
        let kind = if e.records[0].1.is_none() {
            "deletion"
        } else {
            "edit"
        };
        let title = format!(
            "Library history · {}/{} · {} · {kind}",
            self.entry + 1,
            entries.len(),
            e.at.format("%d %b %H:%M")
        );
        let selected = count(n - self.excluded.len(), "template");
        let keys = if self.confirm {
            format!("{OPEN} restore {selected} now · {BACK} back")
        } else {
            format!("{OPEN} review {selected} · calendar stays unchanged")
        };
        let inner = sheet::frame(buf, area, (&title, &keys), area.height.min(36));
        let content = Rect::new(
            inner.x + 1,
            inner.y,
            inner.width.saturating_sub(2),
            inner.height,
        );
        let (room, preview) = Preview::split(content, n);
        let start = (self.at + 1).saturating_sub(room);
        for (i, (old, _)) in e.records.iter().enumerate().skip(start).take(room) {
            let r = Rect {
                y: content.y + (i - start) as u16,
                height: 1,
                ..content
            };
            let mark = if self.excluded.contains(&i) {
                " "
            } else {
                "✓"
            };
            let cursor = if i == self.at { "▶" } else { " " };
            Paragraph::new(Line::styled(
                format!("{cursor}{mark} {} · {}", old.event.name, old.name),
                if self.excluded.contains(&i) {
                    MUTED
                } else {
                    ui::EASY
                },
            ))
            .render(r, buf);
            if i == self.at {
                buf.set_style(r, Style::new().bg(TINT).bold());
            }
        }
        let (old, after) = &e.records[self.at];
        if let Some(after) = after {
            let mut lines = vec![Line::styled(format!("Saved · {}", after.name), HARD)];
            lines.extend(sheet::description_diff(
                &after.description,
                &old.event.description,
                HARD,
            ));
            lines.push(Line::styled(
                format!("Restore · {}", old.event.name),
                ui::EASY,
            ));
            lines.extend(sheet::description_diff(
                &old.event.description,
                &after.description,
                ui::EASY,
            ));
            self.preview.draw(buf, preview, &old.name, lines);
        } else {
            self.preview
                .workout(buf, preview, &old.event, "Restore as new · ");
        }
    }
}
