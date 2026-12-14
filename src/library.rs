//! The Intervals.icu workout library: planning from its templates, and saving workouts to it.

pub mod manage;
use crate::keys;
use ratatui::{
    buffer::Buffer,
    crossterm::event::KeyEvent,
    layout::Rect,
    style::Style,
    text::{Line, Span},
    widgets::{Paragraph, Widget},
};
use serde::{Deserialize, Serialize};
use std::{fs, io, path::PathBuf};
use tui_input::Input;
use uuid::Uuid;

use crate::keys::labels::*;
use crate::{
    data::{RawStep, Workout, Zones},
    days::{clock, profile},
    draft::At,
    interactive::{Refresh, View},
    palette,
    planner::{Job, Mode, copy, count, field, type_into},
    script::Script,
    sheet::{self, Row},
    ui::{HARD, MUTED, ORANGE, TINT},
    workout::{PlanEvent, PlanKey},
};

const EMPTY: &str = "Empty workout";

#[derive(Deserialize)]
pub(crate) struct RawFolder {
    id: i64,
    #[serde(rename = "type")]
    kind: Option<String>,
    name: Option<String>,
    children: Option<Vec<Workout>>,
}

pub struct Folder {
    pub id: i64,
    pub name: String,
    /// An Intervals.icu plan, whose workouts sit on numbered days.
    pub plan: bool,
    /// Keyed by their id in the library.
    pub workouts: Vec<PlanEvent>,
}

impl Folder {
    pub(crate) fn read(raw: RawFolder, zones: &Zones) -> Self {
        let workouts = raw.children.unwrap_or_default();
        Self {
            id: raw.id,
            name: raw.name.unwrap_or_default(),
            plan: raw.kind.as_deref() == Some("PLAN"),
            workouts: (workouts.into_iter())
                .filter_map(|mut w| zones.template(&mut w))
                .collect(),
        }
    }
}

/// Where a workout goes in the library.
#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    Folder(i64),
    NewFolder(String),
    /// In the place of the template with this id.
    Over(i64),
}

#[derive(Clone)]
pub struct Saving {
    pub event: PlanEvent,
    pub place: Place,
}

#[derive(Default, Serialize, Deserialize)]
pub struct Collection {
    recent: Vec<PlanEvent>,
    favourites: Vec<PlanEvent>,
    #[serde(skip)]
    yanked: Vec<PlanEvent>,
    #[serde(skip)]
    pub dirty: bool,
}
impl Collection {
    fn path(athlete: &str) -> io::Result<PathBuf> {
        crate::journal::check_athlete(athlete)?;
        let path = crate::journal::path().ok_or_else(|| io::Error::other("no state folder"))?;
        Ok(path.with_file_name(format!("templates-{athlete}.json")))
    }
    pub fn load(athlete: &str, zones: &Zones) -> io::Result<Self> {
        let mut data: Self = match fs::read(Self::path(athlete)?) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e),
        };
        for event in data.recent.iter_mut().chain(&mut data.favourites) {
            let script = Script::parse(&event.description);
            if !script.blocks.is_empty() {
                event.metrics = zones.measure(&script.steps());
            }
        }
        Ok(data)
    }
    pub fn store(&mut self, athlete: &str) -> io::Result<()> {
        let path = Self::path(athlete)?;
        let dir = path.parent().unwrap();
        fs::create_dir_all(dir)?;
        let f = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(f.as_file(), self)?;
        f.persist(path)?;
        self.dirty = false;
        Ok(())
    }
    fn remember(&mut self, event: &PlanEvent) {
        self.recent.retain(|e| !e.same_workout(event));
        self.recent.insert(0, event.clone());
        self.recent.truncate(12);
        self.dirty = true;
    }
    fn star(&mut self, event: &PlanEvent) {
        if let Some(i) = self.favourites.iter().position(|e| e.same_workout(event)) {
            self.favourites.remove(i);
        } else {
            self.favourites.insert(0, event.clone());
        }
        self.dirty = true;
    }
}
const SOURCES: [&str; 4] = ["Library", "Recent", "Favourites", "Calendar"];
const TARGETS: [&str; 3] = ["All", "Pace", "Power"];
fn accepts(e: &PlanEvent, target: usize) -> bool {
    match target {
        1 => e.metrics.steps.iter().any(|s| s.pace.is_some()),
        2 => uses_power(&Script::parse(&e.description).steps()),
        _ => true,
    }
}
fn filter_bar(buf: &mut Buffer, r: Rect, target: usize) {
    let mut spans = vec![Span::styled(format!("{FILTER} target   "), MUTED)];
    for (i, t) in TARGETS.iter().enumerate() {
        let style = if target == i {
            Style::new().fg(crate::ui::ACCENT).bg(TINT).bold()
        } else {
            Style::new().fg(MUTED)
        };
        let mark = if target == i { "●" } else { " " };
        spans.push(Span::styled(format!(" {mark} {t:<6}"), style));
    }
    Paragraph::new(Line::from(spans)).render(r, buf);
}
/// The list `o` opens.
pub struct Picker {
    source: usize,
    target: usize,
    scroll: usize,
    input: Input,
    at: usize,
    /// Where the cursor was, which is where the workout goes.
    from: At,
    /// What the workout will be known by, also while it is only a preview.
    key: PlanKey,
}

/// The sheet `S` opens.
pub struct Save {
    back: Option<Box<manage::Manager>>,
    event: PlanEvent,
    name: Input,
    /// The folder picked; one past the last is a new one.
    at: usize,
    folder: Input,
    ask: Ask,
    problem: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Ask {
    Name,
    Folder,
    NewFolder,
    /// The folder has a workout of that name, with this id.
    Replace(i64),
    Saving,
}

impl View {
    /// Has the library fetched, unless it is here or on its way.
    fn want_library(&mut self) {
        let failed = matches!(self.fetch, Refresh::Failed(_));
        if failed || (self.library.is_none() && self.fetch == Refresh::Idle) {
            self.fetch = Refresh::Requested;
        }
    }

    /// Takes in the fetched library.
    pub fn shelve(&mut self, library: Result<Vec<Folder>, String>) {
        match library {
            Ok(library) => {
                // A fetch asked for meanwhile knows of changes this one may have missed.
                if self.fetch == Refresh::Running {
                    self.fetch = Refresh::Idle;
                }
                self.library = Some(library);
                self.focus_saved_template();
            }
            Err(err) => self.fetch = Refresh::Failed(err),
        }
        if let Mode::Pick(_) = self.mode {
            self.preview_template();
        }
        self.start_folder();
    }

    /// Every template once, going by what the list shows of it, those in folders before those that only occur in plans.
    fn templates(&self) -> Vec<(&str, &PlanEvent)> {
        let mut folders: Vec<&Folder> = self.library.iter().flatten().collect();
        folders.sort_by_key(|f| f.plan);
        let mut out: Vec<(&str, &PlanEvent)> = Vec::new();
        for folder in folders {
            for event in &folder.workouts {
                let same = |other: &PlanEvent| {
                    (&other.name, &other.description) == (&event.name, &event.description)
                };
                if !out.iter().any(|(_, other)| same(other)) {
                    out.push((&folder.name, event));
                }
            }
        }
        out
    }

    /// The templates that match what was typed; `None` stands for an empty workout.
    fn found(&self, picker: &Picker) -> Vec<Option<(String, &PlanEvent)>> {
        let text = picker.input.value();
        let mut all: Vec<_> = match picker.source {
            0 => self
                .templates()
                .into_iter()
                .map(|(folder, event)| Some((folder.to_string(), event)))
                .collect(),
            1 | 2 => {
                let events = if picker.source == 1 {
                    &self.collection.recent
                } else {
                    &self.collection.favourites
                };
                events
                    .iter()
                    .map(|e| Some((SOURCES[picker.source].into(), e)))
                    .collect()
            }
            _ => {
                let mut events: Vec<_> = self.base.events.iter().collect();
                events.sort_by_key(|e| std::cmp::Reverse(e.start));
                events
                    .into_iter()
                    .map(|e| Some((e.start.format("%a %d %b").to_string(), e)))
                    .collect()
            }
        };
        all.retain(|item| {
            item.as_ref()
                .is_some_and(|(_, e)| accepts(e, picker.target))
        });
        if picker.source == 0 && picker.target == 0 {
            all.push(None);
        }
        let name = |t: &Option<(String, &PlanEvent)>| match t {
            Some((folder, event)) => format!("{} {folder}", event.name),
            None => EMPTY.into(),
        };
        let found = palette::find(text, all.iter().map(name));
        found.into_iter().map(|i| all[i].clone()).collect()
    }

    pub fn pick_template(&mut self) {
        self.want_library();
        self.mode = Mode::Pick(Picker {
            source: 0,
            target: 0,
            scroll: 0,
            input: Input::default(),
            at: 0,
            from: self.at(),
            key: PlanKey::New(Uuid::new_v4()),
        });
        self.preview_template();
    }

    /// The workout the picked template would become.
    fn template(&self, picker: &Picker) -> Option<PlanEvent> {
        let (_, event) = self.found(picker).get(picker.at)?.clone()?;
        Some(PlanEvent {
            start: picker.from.date.into(),
            ..copy(event, picker.key)
        })
    }

    fn preview_template(&mut self) {
        let Mode::Pick(picker) = &self.mode else {
            return;
        };
        let (from, event) = (picker.from, self.template(picker));
        self.redraft();
        self.return_to(from);
        if let Some(event) = event {
            self.preview_workout(event);
        }
    }

    pub fn press_picker(&mut self, key: KeyEvent) {
        let Mode::Pick(picker) = &self.mode else {
            return;
        };
        let stop = STOP.matches(key);
        let found = self.found(picker);
        let (n, empty) = (found.len(), matches!(found.get(picker.at), Some(None)));
        let (from, event) = (picker.from, self.template(picker));
        if stop || matches!(key.code, keys::BACK | keys::OPEN) {
            let enter = key.code == keys::OPEN;
            if enter && n == 0 {
                return;
            }
            self.mode = Mode::Normal;
            self.redraft();
            self.return_to(from);
            match event {
                Some(event) if enter => {
                    self.collection.remember(&event);
                    self.keep(event)
                }
                _ if enter && empty => self.start_empty(),
                _ => {}
            }
            return;
        }
        if let Mode::Pick(picker) = &mut self.mode {
            if matches!(key.code, keys::NEXT | keys::PREV) {
                picker.source = (picker.source + if key.code == keys::NEXT { 1 } else { 3 }) % 4;
                picker.at = 0;
            } else if FILTER.matches(key) {
                picker.target = (picker.target + 1) % 3;
                picker.at = 0;
            } else if FAVOURITE.matches(key) {
                if let Some(e) = event {
                    self.collection.star(&e);
                    if picker.source == 2 {
                        picker.at = picker.at.min(n.saturating_sub(2));
                    }
                }
            } else if matches!(key.code, keys::PREVIEW_UP | keys::PREVIEW_DOWN) {
                picker.scroll = picker
                    .scroll
                    .saturating_add_signed(if key.code == keys::PREVIEW_UP { -3 } else { 3 });
                return;
            } else if let Some(at) = palette::moved(key, Some(picker.at), n) {
                picker.at = at;
            } else {
                type_into(&mut picker.input, key);
                picker.at = 0;
            }
            picker.scroll = 0;
        }
        self.preview_template();
    }

    pub fn draw_picker(&self, picker: &Picker, buf: &mut Buffer, area: Rect) {
        let found = self.found(picker);
        let templates = self.templates();
        let wanted = 6;
        let day = if self.selection.is_some() {
            let days = self.selected_days();
            let dates = |i| self.report.date(i).format("%a %d").to_string();
            match days.as_slice() {
                [one] => dates(*one),
                [first, .., last] if *last - *first + 1 == days.len() => {
                    format!(
                        "{} days · {} to {}",
                        days.len(),
                        dates(*first),
                        dates(*last)
                    )
                }
                _ if days.len() <= 4 => format!(
                    "{} days · {}",
                    days.len(),
                    days.iter()
                        .map(|&i| dates(i))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                _ => format!("{} marked days", days.len()),
            }
        } else {
            picker.from.date.format("%a %m-%d").to_string()
        };
        let title = format!(
            "New workout · {day} · {} · {}/{}",
            SOURCES[picker.source],
            (picker.at + 1).min(found.len()),
            found.len()
        );
        let keys = format!(
            "{PICK_J}/{PICK_K} move · {NEXT} source · {FAVOURITE} star · {PREVIEW_DOWN} steps · {OPEN} add · {BACK}"
        );
        // The state of the library takes a line of its own.
        let note = if picker.source != 0 {
            None
        } else {
            match (&self.fetch, &self.library) {
                (Refresh::Failed(err), _) => Some(Span::styled(err.clone(), HARD)),
                (_, None) => Some(Span::styled("Loading your library…", MUTED)),
                (_, Some(_)) if templates.is_empty() => Some(Span::styled(
                    format!(
                        "Your Intervals.icu library is empty · {} saves the workout under the cursor",
                        palette::Action::Save.key()
                    ),
                    MUTED,
                )),
                _ => None,
            }
        };
        let extra = 2 * u16::from(note.is_some());
        let inner = sheet::frame(buf, area, (&title, &keys), 22);
        let line = |y: u16| Rect::new(inner.x + 1, y, inner.width.saturating_sub(2), 1);
        if inner.height < 3 + extra {
            return;
        }
        filter_bar(buf, line(inner.y + 1), picker.target);
        let mut input = vec![Span::styled("› ", Style::new().fg(ORANGE).bold())];
        input.extend(field(&picker.input));
        Paragraph::new(Line::from(input)).render(line(inner.y), buf);
        if let Some(note) = note {
            Paragraph::new(note).render(line(inner.bottom() - 1), buf);
        }
        let preview = inner.height.saturating_sub(extra + 6).min(wanted);
        let room = usize::from(inner.height - 2 - extra - preview);
        if preview >= 2
            && let Some(Some((_, event))) = found.get(picker.at)
        {
            let top = inner.bottom() - extra - preview;
            let hard = clock(event.metrics.zones[2..].iter().sum());
            let starred = self
                .collection
                .favourites
                .iter()
                .any(|e| e.same_workout(event));
            let star = if starred { "★" } else { "◇" };
            let mut lines: Vec<_> = event
                .description
                .lines()
                .filter(|l| !l.trim().is_empty())
                .collect();
            if lines.is_empty() {
                lines.push("No structured steps");
            }
            let start = picker
                .scroll
                .min(lines.len().saturating_sub(usize::from(preview - 1)));
            let effort = if uses_power(&Script::parse(&event.description).steps()) {
                String::from("Power · hard time unknown")
            } else {
                format!("{hard} hard")
            };
            let header = format!(
                "{star} {} · {effort} · {}/{} lines",
                event.name,
                start + 1,
                lines.len()
            );
            Paragraph::new(Line::styled(header, ORANGE)).render(line(top), buf);
            for (i, l) in lines
                .iter()
                .skip(start)
                .take(usize::from(preview - 1))
                .enumerate()
            {
                Paragraph::new(*l).render(line(top + 1 + i as u16), buf);
            }
        }
        let top = (picker.at + 1).saturating_sub(room);
        let names = found
            .iter()
            .flatten()
            .map(|(_, e)| Line::raw(&e.name).width());
        let widest = names.max().unwrap_or(0) as u16;
        for (i, template) in found.iter().enumerate().skip(top).take(room) {
            let place = line(inner.y + 2 + (i - top) as u16);
            if i == picker.at {
                let whole = Rect::new(inner.x, place.y, inner.width, 1);
                buf.set_style(whole, Style::new().bg(TINT).bold());
            }
            match template {
                Some((folder, event)) => draw_template(folder, event, widest, buf, place),
                None => Paragraph::new(EMPTY).render(place, buf),
            }
        }
        if found.is_empty() {
            let none = Line::styled(
                match picker.source {
                    1 => "No recent matches · add from the library",
                    2 => "No favourites here · * saves a template",
                    _ => "Nothing by that name",
                },
                MUTED,
            );
            Paragraph::new(none).render(line(inner.y + 2), buf);
        }
    }

    /// Asks under what name and in which folder to save the workout under the cursor. One that
    /// has been run can be saved like any other.
    pub fn save_template(&mut self) {
        self.selection = None;
        let (open, locked) = self.targets();
        let key = open.first().or(locked.first()).copied();
        let Some(event) = key.and_then(|key| self.planned(key)) else {
            self.notice = Some("No planned workout here".into());
            return;
        };
        self.want_library();
        self.mode = Mode::Save(Box::new(Save {
            back: None,
            name: event.name.clone().into(),
            event,
            at: 0,
            folder: Input::default(),
            ask: Ask::Name,
            problem: None,
        }));
        self.start_folder();
    }

    /// Folders a workout can be saved in. Plans want a day with it, so they aren't offered.
    fn folders(&self) -> Vec<&Folder> {
        let folders = self.library.iter().flatten();
        folders.filter(|f| !f.plan).collect()
    }

    /// Puts the cursor on the folder saved to last, as long as none is being picked.
    fn start_folder(&mut self) {
        let last = self.folder.as_deref();
        let at = self.folders().iter().position(|f| Some(&*f.name) == last);
        if let Mode::Save(save) = &mut self.mode
            && save.ask == Ask::Name
        {
            save.at = at.unwrap_or(0);
        }
    }

    pub fn press_save(&mut self, key: KeyEvent) {
        let folders: Vec<(i64, String)> = (self.folders().iter())
            .map(|f| (f.id, f.name.clone()))
            .collect();
        let Mode::Save(save) = &mut self.mode else {
            return;
        };
        let stop = STOP.matches(key);
        if save.ask == Ask::Saving {
            return;
        }
        save.problem = None;
        if stop || key.code == keys::BACK {
            save.ask = match save.ask {
                Ask::NewFolder | Ask::Replace(_) if !stop => Ask::Folder,
                Ask::Folder if !stop && save.back.is_none() => Ask::Name,
                _ => {
                    self.mode = save.back.take().map_or(Mode::Normal, Mode::Manage);
                    return;
                }
            };
            return;
        }
        match (save.ask, key.code) {
            (Ask::Name, keys::OPEN) if save.name.value().trim().is_empty() => {
                save.problem = Some("The name is empty".into());
            }
            (Ask::Name, keys::OPEN) => save.ask = Ask::Folder,
            (Ask::Name, _) => type_into(&mut save.name, key),
            (Ask::Folder, _) if self.library.is_none() => {
                if key.code == keys::OPEN {
                    self.want_library();
                }
            }
            (Ask::Folder, keys::OPEN) => match folders.get(save.at) {
                Some(&(id, _)) => self.save_in(id),
                None => save.ask = Ask::NewFolder,
            },
            (Ask::Folder, _) => {
                let n = folders.len() + 1;
                let code = crate::planner::letter(key.code);
                let code = match code {
                    keys::ROW_DOWN => keys::PICK_DOWN,
                    keys::ROW_UP => keys::PICK_UP,
                    other => other,
                };
                let key = KeyEvent { code, ..key };
                save.at = palette::moved(key, Some(save.at), n).unwrap_or(save.at);
            }
            (Ask::NewFolder, keys::OPEN) => {
                let name = save.folder.value().trim().to_string();
                if name.is_empty() {
                    save.problem = Some("The name is empty".into());
                } else if let Some(at) = folders.iter().position(|(_, n)| *n == name) {
                    save.at = at;
                    self.save_in(folders[at].0);
                } else {
                    self.send_to(Place::NewFolder(name));
                }
            }
            (Ask::NewFolder, _) => type_into(&mut save.folder, key),
            (Ask::Replace(id), _) if REPLACE.matches(key) => self.send_to(Place::Over(id)),
            (Ask::Replace(_), _) if BOTH.matches(key) => {
                if let Some(&(id, _)) = folders.get(save.at) {
                    self.send_to(Place::Folder(id));
                }
            }
            _ => {}
        }
    }

    /// Saves in a folder, unless it has a workout of that name already.
    fn save_in(&mut self, id: i64) {
        let Mode::Save(save) = &self.mode else {
            return;
        };
        let name = save.name.value().trim();
        let folder = self.library.iter().flatten().find(|f| f.id == id);
        let same = folder.and_then(|f| f.workouts.iter().find(|w| w.name == name));
        match same.map(|w| w.key) {
            Some(PlanKey::Sent(id)) => {
                if let Mode::Save(save) = &mut self.mode {
                    save.ask = Ask::Replace(id);
                }
            }
            _ => self.send_to(Place::Folder(id)),
        }
    }

    fn send_to(&mut self, place: Place) {
        let Mode::Save(save) = &mut self.mode else {
            return;
        };
        save.ask = Ask::Saving;
        let event = PlanEvent {
            name: save.name.value().trim().into(),
            ..save.event.clone()
        };
        self.job = Some(Job::Save(Box::new(Saving { event, place })));
    }

    /// Takes in the result of saving. A failure leaves the sheet open to try again.
    pub fn saved(&mut self, result: Result<(), String>) {
        // Also after a failure: a new folder may have been made before it.
        self.fetch = Refresh::Requested;
        let Mode::Save(save) = &mut self.mode else {
            return;
        };
        if let Err(err) = result {
            save.ask = Ask::Folder;
            save.problem = Some(err);
            return;
        }
        let back = save.back.take();
        let name = save.name.value().trim().to_string();
        let (at, new) = (save.at, save.folder.value().trim().to_string());
        let folder = self.folders().get(at).map(|f| f.name.clone());
        let folder = folder.unwrap_or(new);
        self.mode = back.map_or(Mode::Normal, Mode::Manage);
        self.notice = Some(format!("Saved {name} to {folder}"));
        self.folder = Some(folder);
    }

    pub fn draw_save(&self, save: &Save, buf: &mut Buffer, area: Rect) {
        let mut name = vec![Span::styled("Name  ", Style::new().fg(ORANGE).bold())];
        if save.ask == Ask::Name {
            name.extend(field(&save.name));
        } else {
            name.push(Span::raw(save.name.value().trim().to_string()));
        }
        let mut rows = vec![Row::new(name), Row::default()];
        let folders = self.folders();
        match (&self.library, &self.fetch) {
            (Some(_), _) => {
                for folder in &folders {
                    let n = count(folder.workouts.len(), "workout");
                    let right = Line::styled(n, MUTED);
                    rows.push(Row::new(folder.name.clone()).right(right));
                }
                rows.push(if save.ask == Ask::NewFolder {
                    let mut new =
                        vec![Span::styled("New folder  ", Style::new().fg(ORANGE).bold())];
                    new.extend(field(&save.folder));
                    Row::new(new)
                } else {
                    Row::new("New folder…")
                });
            }
            (None, Refresh::Failed(err)) => rows.push(sheet::warning(err, HARD)),
            (None, _) => rows.push(Row::new(Line::styled("Loading your library…", MUTED))),
        }
        let mut at = match save.ask {
            Ask::Name => 0,
            _ => 2 + save.at,
        };
        let cursor = self.library.is_some() && matches!(save.ask, Ask::Folder | Ask::NewFolder);
        let (warning, keys) = match save.ask {
            Ask::Name => (None, format!("{OPEN} pick a folder · {BACK} back")),
            Ask::Folder if self.library.is_none() => {
                (None, format!("{OPEN} try again · {BACK} back"))
            }
            Ask::Folder => (
                None,
                format!("{OPEN} save · {ROW_DOWN}/{ROW_UP} folder · {BACK} back"),
            ),
            Ask::NewFolder => (None, format!("{OPEN} save · {BACK} back")),
            Ask::Saving => (None, "Saving…".into()),
            Ask::Replace(_) => {
                let folder = folders.get(save.at).map_or("", |f| f.name.as_str());
                let text = format!("{folder} already has {}", save.name.value().trim());
                (
                    Some(text),
                    format!("{REPLACE} replace it · {BOTH} keep both · {BACK} back"),
                )
            }
        };
        if let Some(text) = warning.or(save.problem.clone()) {
            rows.push(Row::default());
            rows.push(sheet::warning(text, HARD));
            // With many folders, what went wrong still has to be seen.
            if !cursor && save.ask != Ask::Name {
                at = rows.len() - 1;
            }
        }
        let at = at.min(rows.len() - 1);
        sheet::draw(buf, area, ("Save to library", &keys), &rows, at, cursor);
    }
}

/// Name, folder, profile, time and load, as far as they fit.
fn draw_template(folder: &str, event: &PlanEvent, widest: u16, buf: &mut Buffer, place: Rect) {
    const PROFILE: u16 = 12;
    let load = if uses_power(&Script::parse(&event.description).steps()) {
        Span::styled("power", ORANGE)
    } else {
        let load = event.metrics.load;
        Span::raw(load.map_or("L?".into(), |l| format!("L{l:.0}")))
    };
    let numbers = Line::from(vec![
        Span::raw(format!("{:>6}  ", clock(event.metrics.secs))),
        Span::raw(" ".repeat(5 - load.width().min(5))),
        load,
    ]);
    let right = numbers.width() as u16;
    Paragraph::new(numbers.right_aligned()).render(place, buf);
    let mut room = place.width.saturating_sub(right + 2);
    if room >= 2 * PROFILE {
        let bars = Rect {
            x: place.x + room - PROFILE,
            width: PROFILE,
            ..place
        };
        profile(buf, bars, &event.metrics.profile);
        room -= PROFILE + 2;
    }
    let name = widest.min(room * 3 / 5);
    buf.set_stringn(place.x, place.y, &event.name, name.into(), Style::new());
    let left = room.saturating_sub(name + 2);
    let style = Style::new().fg(MUTED);
    buf.set_stringn(place.x + name + 2, place.y, folder, left.into(), style);
}

fn uses_power(steps: &[RawStep]) -> bool {
    let power = |s: &RawStep| s.power.is_some() || uses_power(&s.steps);
    steps.iter().any(power)
}

#[cfg(test)]
pub(crate) mod tests {
    use serde_json::json;

    use super::*;

    /// Two folders and a plan that repeats one of their workouts.
    pub(crate) fn library() -> Vec<Folder> {
        let easy = json!({"id": 1, "name": "Easy 45m", "type": "Run", "icu_training_load": 99,
            "description": "- 45m 71-76% Pace", "moving_time": 2700, "folder_id": 7});
        let hills = json!({"id": 2, "name": "Hills", "type": "Run", "icu_training_load": 818,
            "description": "8x\n- 1m z5\n- 2m 1-50%", "moving_time": 1440});
        let ride = json!({"id": 3, "name": "Ride", "type": "Ride"});
        let plan = json!({"id": 4, "name": "Long", "type": "Run", "day": 3,
            "description": "- 80m 70-76% Pace", "moving_time": 4800});
        let raw: Vec<RawFolder> = serde_json::from_value(json!([
            {"id": 9, "type": "PLAN", "name": "Sherman", "children": [easy, plan]},
            {"id": 7, "type": "FOLDER", "name": "Singles", "children": [easy]},
            {"id": 8, "type": "FOLDER", "name": "Workouts", "children": [hills, ride]},
            {"id": 10, "type": "PLAN", "name": "Nothing", "children": null},
        ]))
        .unwrap();
        let zones = Zones {
            threshold: Some(3.125),
            ..Zones::default()
        };
        raw.into_iter().map(|f| Folder::read(f, &zones)).collect()
    }

    #[test]
    fn templates_count_under_todays_zones_and_only_runs_are_kept() {
        let library = library();
        let sizes: Vec<usize> = library.iter().map(|f| f.workouts.len()).collect();
        assert_eq!(sizes, [2, 1, 1, 0]);
        let easy = &library[1].workouts[0];
        assert_eq!(easy.metrics.load, Some(41.0), "not what was stored with it");
        let hills = &library[2].workouts[0];
        assert_eq!(hills.metrics.load, None);
        assert!(uses_power(&Script::parse(&hills.description).steps()));
        assert!(!uses_power(&Script::parse(&easy.description).steps()));
    }
}
