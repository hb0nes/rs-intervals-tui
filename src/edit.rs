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
    workout::{self, FileError, PlanEvent},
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

fn duration(before: f64, after: f64) -> String {
    let a = before.round() as u64;
    let b = after.round() as u64;
    let format = if a.is_multiple_of(60) && b.is_multiple_of(60) {
        clock
    } else {
        crate::detail::clock_long
    };
    if a == b {
        format(after)
    } else {
        format!("{} → {}", format(before), format(after))
    }
}

#[test]
fn change_preview_preserves_unchanged_steps_after_an_insertion() {
    let before = "Warmup\n- 12m 70% Pace\n\n4x\n- 6m 94% Pace\n- 1m 60% Pace";
    let after = before.replace("4x", "- 1m 80% Pace\n\n4x");
    let lines = sheet::description_diff(&after, before, EASY);
    assert_eq!(lines.len(), 6);
    assert_eq!(lines[4].to_string(), "- 6m 94% Pace");
    for (i, line) in lines.iter().enumerate() {
        assert_eq!(
            line.spans.iter().any(|s| s.style.fg == Some(EASY)),
            i == 2,
            "{line:?}"
        );
    }
    assert_eq!(duration(1800., 1815.), "30:00 → 30:15");
    assert_eq!(duration(1800., 1800.), "30m");
}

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
    pub command: Option<crate::palette::Palette>,
    pub selected: Option<Vec<bool>>,
    pub current: Vec<PlanEvent>,
    pub at: usize,
    preview: Preview,
    retry: Option<(String, usize)>,
    pub problem: Option<String>,
}

fn section_line(text: &str, index: usize) -> usize {
    text.lines()
        .enumerate()
        .filter(|(_, l)| l.starts_with("### workout "))
        .nth(index)
        .map_or(1, |(i, _)| i + 1)
}

impl Review {
    fn new(target: Target, current: Vec<PlanEvent>) -> Self {
        Self {
            target,
            command: None,
            selected: None,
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
        if let Some((text, line)) = &self.retry {
            writing.text = text.clone();
            writing.line = *line;
            return writing;
        }
        let text = {
            let file = if matches!(self.target, Target::Calendar { .. }) {
                PlanEvent::to_file
            } else {
                PlanEvent::template_file
            };
            if self.current.len() == 1 {
                file(&self.current[0])
            } else {
                self.current
                    .iter()
                    .enumerate()
                    .map(|(i, e)| format!("### workout {}\n{}", i + 1, file(e)))
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        };
        writing.line = section_line(&text, self.at);
        writing.text = text;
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
        let calendar = matches!(self.target, Target::Calendar { .. });
        let parsed = workout::read_sections(&text, &self.current, &report.zones, calendar)
            .and_then(|events| {
                if calendar
                    && let Some(i) = events
                        .iter()
                        .position(|e| report.day_index(e.day()).is_none())
                {
                    let date = if events.len() == 1 {
                        2
                    } else {
                        section_line(&text, i) + 2
                    };
                    return Err(FileError::new(i, date, PAST));
                }
                Ok(events)
            });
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
                self.preview.reset();
                self.at = err.row;
                self.problem = Some(format!("Workout {} · {err}", err.row + 1));
                self.retry = Some((text, err.line));
            }
        }
        false
    }

    pub fn adjust(&mut self, change: crate::adjust::Adjustment, zones: &crate::data::Zones) {
        let mut first = None;
        for (i, event) in self.current.iter_mut().enumerate() {
            let next = change.apply(event, zones);
            if !next.same(event) {
                first.get_or_insert(i);
                *event = next;
            }
        }
        self.problem = first
            .is_none()
            .then(|| "No matching steps would change · : adjust again".into());
        self.at = first.unwrap_or(self.at);
        self.preview.reset();
    }

    pub fn command_key(&mut self, key: KeyEvent, zones: &crate::data::Zones) -> bool {
        use crate::palette::{Action, Palette, Pressed};
        if let Some(command) = &mut self.command {
            match command.press(key) {
                Pressed::Close => self.command = None,
                Pressed::Run(Action::Adjust(change)) => {
                    self.command = None;
                    self.adjust(change, zones);
                }
                _ => {}
            }
            true
        } else if COMMAND.matches(key) && self.retry.is_none() {
            self.command = Some(Palette::adjustments());
            true
        } else {
            false
        }
    }

    pub fn included(&self, i: usize) -> bool {
        self.selected.as_ref().is_none_or(|rows| rows[i])
    }
    pub fn footer(&self) -> String {
        if self.selected.is_some() {
            return format!(
                "Library saved · {LIB_MARK} toggle · {LIB_ALL} all · {BACK} skip calendar"
            );
        }
        if self.command.is_some() {
            return "Set warmup / cooldown time or adjust reps by +N, -N or count".into();
        }
        if let Some(err) = &self.problem {
            return err.clone();
        }
        match &self.target {
            Target::Calendar { original, locked } => {
                let total =
                    |events: &[PlanEvent]| events.iter().map(|e| e.metrics.secs).sum::<f64>();
                let skipped = if *locked == 0 {
                    String::new()
                } else {
                    format!(" · {locked} locked")
                };
                format!(
                    "{} total{skipped} · {BATCH_STEPS} steps · {RESET_ROW} reset · {COMMAND} adjust",
                    duration(total(original), total(&self.current))
                )
            }
            Target::Copies(_) => "Creates new templates · : adjust copies".into(),
            Target::Originals(_) => {
                format!("Save to library? · {RESET_ROW} reset · {COMMAND} adjust")
            }
        }
    }

    fn headings(&self, width: u16) -> (String, String) {
        let n = self.current.len();
        if let Some(selected) = &self.selected {
            let count = selected.iter().filter(|on| **on).count();
            return (
                format!("Linked workouts · {count}/{n} selected"),
                format!("{ROW_DOWN}/{ROW_UP} inspect · {OPEN} add selected to draft · {BACK} skip"),
            );
        }
        let changed = self.changed();
        if let Some((_, line)) = &self.retry {
            return (
                format!("Fix workout {} of {n}", self.at + 1),
                format!("{LIB_EDIT} fix line {line} · {BACK} cancel"),
            );
        }
        let (title, action) = match &self.target {
            Target::Calendar { .. } => (
                format!("Update {} · {} changed", count(n, "workout"), changed),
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
                    changed
                ),
                format!("{OPEN} save changes"),
            ),
        };
        let room = width.min(80).saturating_sub(6) as usize;
        let mut keys = format!("{LIB_EDIT} edit · {action} · {BACK} cancel");
        let inspect = format!("{ROW_DOWN}/{ROW_UP} inspect · ");
        let jump = format!("{PREV_CHANGE}/{NEXT_CHANGE} changed · ");
        if n > 1 && inspect.chars().count() + keys.chars().count() <= room {
            if changed > 1
                && inspect.chars().count() + jump.chars().count() + keys.chars().count() <= room
            {
                keys.insert_str(0, &jump);
            }
            keys.insert_str(0, &inspect);
        } else if keys.chars().count() > room {
            keys = format!("{LIB_EDIT} edit · {action} · {BACK}");
        }
        (title, keys)
    }

    pub fn draw(&self, buf: &mut Buffer, area: Rect) {
        let n = self.current.len();
        let (title, keys) = self.headings(area.width);
        if area.width <= 80 && area.height <= 36 {
            ratatui::widgets::Clear.render(area, buf);
        }
        let inner = sheet::frame(buf, area, (&title, &keys), area.height.min(36));
        let content = Rect::new(
            inner.x + 1,
            inner.y,
            inner.width.saturating_sub(2),
            inner.height,
        );
        let (room, preview) = Preview::split(content, n);
        let start = self.at.saturating_sub(room / 2).min(n.saturating_sub(room));
        if n > room {
            let counter = Line::styled(format!(" {}/{} ", self.at + 1, n), EASY);
            Paragraph::new(counter.right_aligned()).render(
                Rect::new(content.x, inner.y.saturating_sub(1), content.width, 1),
                buf,
            );
        }
        for (i, e) in self.current.iter().enumerate().skip(start).take(room) {
            let r = Rect {
                y: content.y + (i - start) as u16,
                height: 1,
                ..content
            };
            let old = self.original(i);
            let symbol = match self.target {
                _ if self.selected.is_some() => {
                    if self.included(i) {
                        "✓"
                    } else {
                        "○"
                    }
                }
                Target::Copies(_) => "+",
                _ if !old.same(e) => "~",
                _ => " ",
            };
            let time = duration(old.metrics.secs, e.metrics.secs);
            let cursor = if self.at == i { "▶" } else { " " };
            let left = Rect {
                width: r.width.saturating_sub(time.chars().count() as u16 + 2),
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
        self.draw_preview(buf, preview);
        if let Some(command) = &self.command {
            command.draw(buf, area);
        }
    }

    fn draw_preview(&self, buf: &mut Buffer, preview: Rect) {
        if let Some((text, line)) = &self.retry {
            let start = line.saturating_sub(3);
            let mut context: Vec<_> = text
                .lines()
                .skip(start)
                .take(5)
                .enumerate()
                .map(|(i, s)| {
                    let number = start + i + 1;
                    if number == *line {
                        Line::styled(format!("▶ {number:>3}  {s}"), Style::new().fg(HARD).bold())
                    } else {
                        Line::styled(format!("  {number:>3}  {s}"), crate::ui::MUTED)
                    }
                })
                .collect();
            if *line > text.lines().count() {
                context.push(Line::styled(format!("▶ {line:>3}  End of file"), HARD));
            }
            self.preview.draw(
                buf,
                preview,
                "Fix the highlighted line · nothing applied",
                context,
            );
            return;
        }
        let old = self.original(self.at);
        let e = &self.current[self.at];
        if old.same(e) {
            self.preview.workout(buf, preview, e, "");
        } else {
            let mut lines = vec![];
            let same_steps = old.description == e.description;
            for (label, a, b, color) in [("Before", old, e, HARD), ("After", e, old, EASY)] {
                lines.push(Line::styled(
                    format!("{label} · {}", self.label(a)),
                    Style::new().fg(color).bold(),
                ));
                if !same_steps {
                    lines.extend(sheet::description_diff(
                        &a.description,
                        &b.description,
                        color,
                    ));
                }
            }
            if same_steps && !e.description.trim().is_empty() {
                lines.push(Line::styled("Steps unchanged", crate::ui::MUTED));
                lines.extend(Preview::steps(e));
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
        if self.preview.scroll(key) || self.retry.is_some() {
            return true;
        }
        if let Some(selected) = &mut self.selected {
            if LIB_MARK.matches(key) {
                selected[self.at] = !selected[self.at];
                return true;
            }
            if LIB_ALL.matches(key) {
                let all = selected.iter().all(|on| *on);
                selected.fill(!all);
                return true;
            }
            if RESET_ROW.matches(key) || (OPEN.matches(key) && !selected.iter().any(|on| *on)) {
                return true;
            }
        }
        if RESET_ROW.matches(key) {
            self.replace_row(self.original(self.at).clone());
            return true;
        }
        let n = self.current.len();
        if NEXT_CHANGE.matches(key) || PREV_CHANGE.matches(key) {
            let next = NEXT_CHANGE.matches(key);
            if let Some(i) = (1..=n)
                .map(|d| {
                    if next {
                        (self.at + d) % n
                    } else {
                        (self.at + n - d) % n
                    }
                })
                .find(|&i| !self.current[i].same(self.original(i)))
            {
                self.at = i;
                self.problem = None;
                self.preview.reset();
            }
            return true;
        }
        let code = letter(key.code);
        if matches!(code, keys::ROW_UP | keys::ROW_DOWN) {
            self.problem = None;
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
                    if let Some((i, e)) = self
                        .current
                        .iter()
                        .enumerate()
                        .find(|(_, e)| !names.insert(&e.name))
                    {
                        self.at = i;
                        self.preview.reset();
                        self.problem = Some(format!(
                            "{} already exists · {LIB_EDIT} rename copies",
                            e.name
                        ));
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
