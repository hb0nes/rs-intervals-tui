//! One text editor and before/after review for calendar plans and library templates.
use crate::{
    data::Report,
    days::clock,
    keys::{self, labels::*},
    library::{
        Folder, Preview,
        manage::{Change, Item, Paste},
    },
    planner::{Job, PAST, Writing, count, letter},
    sheet,
    ui::{EASY, HARD, TINT},
    workout::{self, PlanEvent},
};
use ratatui::{
    buffer::Buffer,
    crossterm::event::KeyEvent,
    layout::Rect,
    style::Style,
    text::Line,
    widgets::{Paragraph, Widget},
};
use std::collections::BTreeSet;

enum Target {
    Calendar {
        original: Vec<PlanEvent>,
        locked: usize,
    },
    Originals(Vec<Item>),
    Copies(Paste),
}

pub struct Review {
    target: Target,
    pub current: Vec<PlanEvent>,
    pub at: usize,
    preview: Preview,
    retry: Option<String>,
    pub problem: Option<String>,
}

impl Review {
    fn new(target: Target, current: Vec<PlanEvent>) -> Self {
        Self {
            target,
            current,
            at: 0,
            preview: Preview::default(),
            retry: None,
            problem: None,
        }
    }

    pub fn calendar(events: Vec<PlanEvent>, locked: usize) -> Self {
        Self::new(
            Target::Calendar {
                original: events.clone(),
                locked,
            },
            events,
        )
    }

    pub fn edit(items: Vec<Item>) -> Self {
        let current = items.iter().map(|i| i.event.clone()).collect();
        Self::new(Target::Originals(items), current)
    }

    pub fn rename(item: Item, event: PlanEvent) -> Self {
        Self::new(Target::Originals(vec![item]), vec![event])
    }

    pub fn paste(folder: &Folder, source: &[PlanEvent]) -> Self {
        let paste = Paste::new(folder, source);
        let current = paste.events.clone();
        Self::new(Target::Copies(paste), current)
    }

    pub fn original(&self, i: usize) -> &PlanEvent {
        match &self.target {
            Target::Calendar { original, .. } => &original[i],
            Target::Originals(items) => &items[i].event,
            Target::Copies(paste) => &paste.events[i],
        }
    }

    fn changed(&self) -> usize {
        self.current
            .iter()
            .enumerate()
            .filter(|(i, e)| !self.original(*i).same(e))
            .count()
    }

    pub fn writing(&self) -> Writing {
        let mut writing = Writing::new(self.current[0].clone(), None);
        writing.text = self.retry.clone().unwrap_or_else(|| {
            let file = if matches!(self.target, Target::Calendar { .. }) {
                PlanEvent::to_file
            } else {
                PlanEvent::template_file
            };
            if self.current.len() == 1 {
                return file(&self.current[0]);
            }
            self.current
                .iter()
                .enumerate()
                .map(|(i, e)| format!("### workout {}\n{}", i + 1, file(e)))
                .collect::<Vec<_>>()
                .join("\n")
        });
        writing
    }

    pub fn written(&mut self, result: Result<Option<String>, String>, report: &Report) -> bool {
        let text = match result {
            Ok(Some(text)) => text,
            Ok(None) => {
                return self.retry.is_none()
                    && !matches!(self.target, Target::Copies(_))
                    && self.changed() == 0;
            }
            Err(err) => {
                self.problem = Some(err);
                return false;
            }
        };
        let parsed = if matches!(self.target, Target::Calendar { .. }) {
            workout::read_sections(&text, &self.current, &report.zones, true).and_then(|events| {
                if events.iter().all(|e| report.day_index(e.day()).is_some()) {
                    Ok(events)
                } else {
                    Err(PAST.into())
                }
            })
        } else {
            workout::read_sections(&text, &self.current, &report.zones, false)
        };
        match parsed {
            Ok(events) => {
                self.preview.reset();
                self.at = events
                    .iter()
                    .zip(&self.current)
                    .position(|(a, b)| !a.same(b))
                    .unwrap_or(self.at);
                self.current = events;
                self.retry = None;
                self.problem = None;
            }
            Err(err) => {
                self.problem = Some(err);
                self.retry = Some(text);
            }
        }
        false
    }

    pub fn footer(&self) -> String {
        if let Some(err) = &self.problem {
            return err.clone();
        }
        match &self.target {
            Target::Calendar { original, locked } => {
                let total =
                    |events: &[PlanEvent]| clock(events.iter().map(|e| e.metrics.secs).sum());
                let skipped = if *locked == 0 {
                    String::new()
                } else {
                    format!(" · {locked} locked")
                };
                format!(
                    "{} → {}{skipped} · {BATCH_STEPS} steps · {RESET_ROW} reset row",
                    total(original),
                    total(&self.current)
                )
            }
            Target::Copies(_) => "Creates new templates. Originals stay in place.".into(),
            Target::Originals(_) => {
                format!("Save directly to the library? · {RESET_ROW} reset row")
            }
        }
    }

    pub fn draw(&self, buf: &mut Buffer, area: Rect) {
        let n = self.current.len();
        let (title, action) = match &self.target {
            Target::Calendar { .. } => (
                format!(
                    "Update {} · {} changed",
                    count(n, "workout"),
                    self.changed()
                ),
                format!("{OPEN} apply to draft"),
            ),
            Target::Copies(paste) => (
                format!("Paste {} into {}", count(n, "template"), paste.name),
                format!("{LEFT}/{RIGHT} folder · {OPEN} paste"),
            ),
            Target::Originals(_) => (
                format!(
                    "Update {} · {} changed",
                    count(n, "library template"),
                    self.changed()
                ),
                format!("{OPEN} save changes"),
            ),
        };
        let keys = if self.retry.is_some() {
            format!("{LIB_EDIT} fix text · {BACK} cancel")
        } else {
            format!("{ROW_DOWN}/{ROW_UP} inspect · {LIB_EDIT} edit · {action} · {BACK} cancel")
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
        for (i, e) in self.current.iter().enumerate().skip(start).take(room) {
            let r = Rect {
                y: content.y + (i - start) as u16,
                height: 1,
                ..content
            };
            let old = self.original(i);
            let symbol = match self.target {
                Target::Copies(_) => "+",
                _ if !old.same(e) => "~",
                _ => " ",
            };
            let time = if old.metrics.secs == e.metrics.secs {
                clock(e.metrics.secs)
            } else {
                format!("{} → {}", clock(old.metrics.secs), clock(e.metrics.secs))
            };
            let cursor = if self.at == i { "▶" } else { " " };
            let left = Rect {
                width: r.width.saturating_sub(time.len() as u16 + 2),
                ..r
            };
            let name = self.label(e);
            Paragraph::new(Line::styled(format!("{cursor}{symbol} {name}"), EASY))
                .render(left, buf);
            Paragraph::new(Line::raw(time).right_aligned()).render(r, buf);
            if self.at == i {
                buf.set_style(r, Style::new().bg(TINT).bold());
            }
        }
        let old = self.original(self.at);
        let e = &self.current[self.at];
        if old.same(e) {
            self.preview.workout(buf, preview, e, "");
        } else {
            let mut lines = vec![];
            for (label, a, b, color) in [("Before", old, e, HARD), ("After", e, old, EASY)] {
                lines.push(Line::styled(
                    format!("{label} · {}", self.label(a)),
                    Style::new().fg(color).bold(),
                ));
                let other: Vec<_> = b.description.lines().collect();
                for (i, line) in a
                    .description
                    .lines()
                    .enumerate()
                    .filter(|(_, l)| !l.trim().is_empty())
                {
                    lines.push(Line::from(sheet::diff(
                        line,
                        other.get(i).copied().unwrap_or(""),
                        color,
                    )));
                }
            }
            let folder = match &self.target {
                Target::Calendar { .. } => "Calendar",
                Target::Originals(items) => &items[self.at].name,
                Target::Copies(p) => &p.name,
            };
            self.preview
                .draw(buf, preview, &format!("Changes · {folder}"), lines);
        }
    }

    fn label(&self, event: &PlanEvent) -> String {
        match self.target {
            Target::Calendar { .. } => {
                format!("{}  {}", event.start.format("%a %d %b"), event.name)
            }
            _ => event.name.clone(),
        }
    }

    pub fn replace_row(&mut self, event: PlanEvent) {
        self.current[self.at] = event;
        self.problem = None;
        self.preview.reset();
    }

    pub fn navigate(&mut self, key: KeyEvent) -> bool {
        if self.retry.is_some() || self.preview.scroll(key) {
            return true;
        }
        if RESET_ROW.matches(key) {
            self.replace_row(self.original(self.at).clone());
            return true;
        }
        let n = self.current.len();
        let code = letter(key.code);
        if matches!(code, keys::ROW_UP | keys::ROW_DOWN) {
            self.at = (self.at + if code == keys::ROW_DOWN { 1 } else { n - 1 }) % n;
            self.preview.reset();
            return true;
        }
        if OPEN.matches(key) && !matches!(self.target, Target::Copies(_)) && self.changed() == 0 {
            self.problem = Some(format!("No changes · {LIB_EDIT} edit · {BACK} back"));
            return true;
        }
        false
    }

    pub fn library_job(
        &mut self,
        key: KeyEvent,
        folders: &[&Folder],
        source: &[PlanEvent],
    ) -> Option<Job> {
        if self.navigate(key) {
            return None;
        }
        let code = letter(key.code);
        match &mut self.target {
            Target::Copies(paste) => {
                let Some(index) = folders.iter().position(|f| f.id == paste.folder) else {
                    self.problem = Some("Folder missing. Reload the library.".into());
                    return None;
                };
                if matches!(code, keys::LEFT | keys::RIGHT) {
                    let shift = if code == keys::LEFT {
                        folders.len() - 1
                    } else {
                        1
                    };
                    let next = Paste::new(folders[(index + shift) % folders.len()], source);
                    for ((current, old), new) in
                        self.current.iter_mut().zip(&paste.events).zip(&next.events)
                    {
                        if current.name == old.name {
                            current.name = new.name.clone();
                        }
                    }
                    *paste = next;
                    self.problem = None;
                    self.preview.reset();
                }
                if OPEN.matches(key) {
                    let mut names: BTreeSet<_> =
                        folders[index].workouts.iter().map(|e| &e.name).collect();
                    if let Some(e) = self.current.iter().find(|e| !names.insert(&e.name)) {
                        self.problem =
                            Some(format!("{} already exists · {TEXT} rename copies", e.name));
                        return None;
                    }
                    paste.events = std::mem::take(&mut self.current);
                    return Some(Job::PasteTemplates(std::mem::take(paste)));
                }
            }
            Target::Originals(items) if OPEN.matches(key) => {
                let updates: Vec<_> = items
                    .iter()
                    .zip(&self.current)
                    .filter(|(i, e)| !i.event.same(e))
                    .map(|(i, e)| (i.clone(), e.clone()))
                    .collect();
                return Some(Job::Manage(Change::Update(updates)));
            }
            _ => {}
        }
        None
    }
}
