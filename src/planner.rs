//! Editing the plan from the dashboard: the draft, its keys, and sending it.

use chrono::{Datelike, NaiveDate, TimeDelta};
use ratatui::{
    buffer::Buffer,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::Rect,
    style::Style,
    text::{Line, Span},
};
use tui_input::{Input, InputRequest};
use uuid::Uuid;

use crate::keys::labels::*;
use crate::{
    api::Outcome,
    data::Planned,
    draft::{At, Changes, Edit, Mark},
    interactive::{Refresh, Reveal, View},
    journal::{self, Entry},
    keys,
    library::{Picker, Save, Saving},
    operations::{self, Kind, OtherWeek, Proposal},
    palette::{self, Action, Palette},
    sheet::{self, Conflicts, Row},
    steps::{DEFAULT_NAME, Editor, Pressed, STEADY},
    ui::{self, DAYS, HARD, MUTED, ORANGE, signed},
    workout::{PlanEvent, PlanKey},
};

/// What the keys go to.
#[derive(Default)]
pub enum Mode {
    #[default]
    Normal,
    /// Quitting waits for a decision about unsent changes.
    Quit,
    Recover,
    Manage(Box<crate::library::manage::Manager>),
    Batch(Box<crate::batch::Batch>),
    Command(Palette),
    Rename(Box<PlanEvent>, Input),
    Propose(Proposal),
    Week(OtherWeek),
    Compare(crate::compare::Compare),
    Build(Box<crate::block::Builder>),
    Review(Review),
    /// Earlier sends, newest first, to take one back.
    Reverts(Vec<Entry>, usize),
    Carry(Carry),
    /// A template for a new workout.
    Pick(Picker),
    /// To the library.
    Save(Box<Save>),
    Steps(Box<Editor>),
    /// Text from the editor that can't be read, and why.
    Broken(Box<Writing>, String),
}

/// A workout on its way through the user's editor, with the text to start from.
pub struct Writing {
    event: PlanEvent,
    pub text: String,
    pub line: usize,
    /// The step editor to come back to.
    steps: Option<Box<Editor>>,
}

impl Writing {
    pub fn new(event: PlanEvent, steps: Option<Box<Editor>>) -> Self {
        let text = event.to_file();
        Self {
            event,
            text,
            steps,
            line: 1,
        }
    }
}

/// Workouts picked up with `m`, drawn where they would land.
pub struct Carry {
    events: Vec<PlanEvent>,
    days: i64,
    /// Where they were picked up.
    from: At,
}

/// A contiguous range or individually marked days.
pub struct Selection {
    anchor: usize,
    weeks: bool,
    marked: Option<std::collections::BTreeSet<usize>>,
}

/// Workouts taken with `y` or `d`, each with its distance in days from `start`.
pub struct Register {
    weeks: bool,
    start: NaiveDate,
    events: Vec<PlanEvent>,
}

#[derive(Clone, Copy)]
pub enum Repeat {
    Delete,
    Paste,
    Propose(Kind),
}

pub const PAST: &str = "Past the loaded weeks · start with a higher week count";

#[derive(Clone, Copy, PartialEq)]
enum Write {
    Review,
    Send,
    SendQuit,
}

pub struct Review {
    folds: sheet::Folds,
    pub id: Uuid,
    at: usize,
    check: Check,
    conflicts: Conflicts,
    /// Changes sent so far, and of how many, once under way.
    sending: Option<(usize, usize)>,
    write: Write,
}

impl Review {
    fn inline(&self) -> bool {
        self.write != Write::Review
            && (matches!(self.check, Check::Waiting) || self.sending.is_some())
    }

    fn progress_text(&self) -> String {
        match self.sending {
            Some((done, total)) => format!("Sending {} of {total}…", (done + 1).min(total)),
            None => format!("Checking what changed on Intervals.icu… · {BACK} back"),
        }
    }
}

enum Check {
    Waiting,
    Done,
    Failed(String),
}

/// Work for a background thread.
pub enum Job {
    Check(Uuid, Changes),
    Send(Changes),
    Save(Box<Saving>),
    Manage(crate::library::manage::Change),
    PasteTemplates(crate::library::manage::Paste),
}

/// The outcome of a send, and why the journal could not be written, if it couldn't.
pub struct Sent {
    pub outcome: Outcome,
    pub journal: Option<String>,
}

/// "1 change", "2 changes".
pub fn count(n: usize, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

/// Arrow keys as the letters that move the same way.
pub fn letter(code: KeyCode) -> KeyCode {
    match code {
        KeyCode::Left => keys::LEFT,
        KeyCode::Right => keys::RIGHT,
        keys::PICK_UP => keys::ROW_UP,
        keys::PICK_DOWN => keys::ROW_DOWN,
        other => other,
    }
}

/// Types a key into a text field.
pub fn type_into(input: &mut Input, key: KeyEvent) {
    let control = key.modifiers.contains(KeyModifiers::CONTROL);
    let request = match key.code {
        _ if WORD.matches(key) => InputRequest::DeletePrevWord,
        _ if CLEAR.matches(key) => InputRequest::DeleteLine,
        _ if HOME.matches(key) => InputRequest::GoToStart,
        _ if TAIL.matches(key) => InputRequest::GoToEnd,
        KeyCode::Char(c) if !control => InputRequest::InsertChar(c),
        KeyCode::Backspace => InputRequest::DeletePrevChar,
        KeyCode::Delete => InputRequest::DeleteNextChar,
        KeyCode::Left => InputRequest::GoToPrevChar,
        KeyCode::Right => InputRequest::GoToNextChar,
        KeyCode::Home => InputRequest::GoToStart,
        KeyCode::End => InputRequest::GoToEnd,
        _ => return,
    };
    input.handle(request);
}

/// A text field with its cursor drawn in.
pub fn field(input: &Input) -> Vec<Span<'static>> {
    let mut chars = input.value().chars();
    let before: String = chars.by_ref().take(input.cursor()).collect();
    let under = chars.next().unwrap_or(' ');
    vec![
        Span::raw(before),
        Span::styled(under.to_string(), Style::new().reversed()),
        Span::raw(chars.collect::<String>()),
    ]
}

pub fn draw_input(buf: &mut Buffer, area: Rect, input: &Input) {
    use ratatui::widgets::{Clear, Paragraph, Widget};
    if area.is_empty() {
        return;
    }
    Clear.render(area, buf);
    let offset = input.visual_scroll(area.width.saturating_sub(1) as usize);
    Paragraph::new(Line::from(field(input)))
        .style(Style::new().bg(ui::TINT).fg(ui::ACCENT).bold())
        .scroll((0, offset as u16))
        .render(area, buf);
}

impl View {
    /// Ends the program, unless unsent changes need a decision first.
    pub fn quit(&mut self) -> bool {
        if self.draft.changes.is_empty() {
            return false;
        }
        self.mode = Mode::Quit;
        true
    }

    /// Keys that edit the plan; false leaves the key to the dashboard.
    pub fn press_plan(&mut self, code: KeyCode) -> bool {
        if code == keys::OPEN && self.selection.is_some() {
            self.edit_workouts(true);
            return true;
        }
        let KeyCode::Char(c) = code else {
            return code == keys::BACK && self.selection.take().is_some();
        };
        if let Some(action) = Palette::binding(self.focus == DAYS, self.focus <= DAYS, c) {
            if action == Action::Scale && Action::scale_delta(code) == Some(10) {
                self.scale(110)
            } else {
                self.run(action);
            }
            return true;
        }
        match code {
            keys::UNDO => self.travel(true),
            keys::COMMAND => {
                self.mode = Mode::Command(Palette::new(self.focus == DAYS, self.focus <= DAYS))
            }

            _ if self.focus > DAYS => return false,
            KeyCode::Char(
                keys::H | keys::J | keys::K | keys::L | keys::WEEK_BACK | keys::WEEK_AHEAD,
            ) if self.selection.is_some() => self.extend(c),
            keys::SELECT | keys::WEEKS => {
                let weeks = self.focus != DAYS;
                let sparse = !weeks && code == keys::WEEKS;
                self.selection = if self
                    .selection
                    .as_ref()
                    .is_some_and(|s| s.marked.is_some() == sparse)
                {
                    None
                } else {
                    Some(Selection {
                        anchor: self.day,
                        weeks,
                        marked: sparse.then(|| [self.day].into()),
                    })
                };
            }
            keys::TOGGLE_DAY if self.selection.is_some() => {
                if self.focus == 0 {
                    if self.span().1 - self.span().0 >= 7 {
                        self.notice = Some(format!("Multiple weeks selected · {BACK} clears"));
                        return true;
                    }
                    self.focus = DAYS;
                    self.selection = Some(Selection {
                        anchor: self.day,
                        weeks: false,
                        marked: Some([self.day].into()),
                    });
                    self.show();
                } else if let Some(marked) = self.selection.as_mut().and_then(|s| s.marked.as_mut())
                {
                    if !marked.insert(self.day) && marked.len() > 1 {
                        marked.remove(&self.day);
                    }
                } else {
                    let (first, last) = self.span();
                    self.selection.as_mut().unwrap().marked = Some((first..=last).collect());
                }
            }
            keys::REPEAT => match self.last {
                Some(Repeat::Delete) => self.delete(),
                Some(Repeat::Paste) => self.paste(),
                Some(Repeat::Propose(kind)) => self.propose_again(kind),
                None => self.notice = Some("Nothing to repeat".into()),
            },
            _ => return false,
        }
        true
    }

    /// Keys for whatever is open over the dashboard; false ends the program.
    pub fn press_mode(&mut self, key: KeyEvent) -> bool {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        let stop = STOP.matches(key);
        if control
            && !stop
            && matches!(
                self.mode,
                Mode::Propose(_)
                    | Mode::Carry(_)
                    | Mode::Build(_)
                    | Mode::Compare(_)
                    | Mode::Week(_)
                    | Mode::Review(_)
                    | Mode::Reverts(..)
            )
        {
            return true;
        }
        match &mut self.mode {
            Mode::Normal => {}
            Mode::Recover => match key.code {
                keys::LEAVE | keys::BACK => return false,
                keys::DROP if !control => {
                    self.draft = Default::default();
                    self.mode = Mode::Normal;
                    self.redraft();
                }
                keys::RESTORE | keys::OPEN if !control => {
                    self.mode = Mode::Normal;
                    self.redraft();
                    if let Some(date) = self
                        .draft
                        .changes
                        .values()
                        .filter_map(|c| c.shown().map(PlanEvent::day))
                        .min()
                        && let Some(day) = self.report.day_index(date)
                    {
                        self.go(day);
                        self.show();
                    }
                    self.notice =
                        Some(format!("Draft recovered · {} review", Action::Review.key()));
                }
                _ => {}
            },
            Mode::Quit => match key.code {
                keys::SAVE if !control => return false,
                keys::DISCARD if !control => return false,
                _ if stop => self.mode = Mode::Normal,
                keys::WRITE if !control => self.review(Write::SendQuit),
                keys::STAY => self.mode = Mode::Normal,
                _ => {}
            },
            Mode::Manage(_) => self.press_manager(key),
            Mode::Batch(_) => self.press_batch(key),
            Mode::Command(palette) => match palette.press(key) {
                palette::Pressed::Stay => {}
                palette::Pressed::Close => self.mode = Mode::Normal,
                palette::Pressed::Unknown(text) => {
                    self.mode = Mode::Normal;
                    self.notice = Some(format!("Not a command: {text}"));
                }
                palette::Pressed::Run(action) => {
                    self.mode = Mode::Normal;
                    return self.run(action);
                }
            },
            Mode::Rename(event, input) => match key.code {
                _ if key.code == keys::BACK || stop => self.mode = Mode::Normal,
                keys::OPEN => {
                    let name = input.value().trim().to_string();
                    if name.is_empty() {
                        self.notice = Some("The name is empty".into());
                    } else {
                        let event = PlanEvent {
                            name,
                            ..*event.clone()
                        };
                        self.mode = Mode::Normal;
                        self.keep(event);
                    }
                }
                _ => type_into(input, key),
            },
            Mode::Propose(_) => self.press_proposal(key),
            Mode::Build(_) => self.press_block(key),
            Mode::Compare(_) => self.press_compare(key),
            Mode::Week(_) => self.press_week(key),
            Mode::Pick(_) => self.press_picker(key),
            Mode::Save(_) => self.press_save(key),
            Mode::Review(_) => self.press_review(key, stop),
            Mode::Reverts(entries, at) => match key.code {
                keys::ROW_DOWN | keys::PICK_DOWN => *at = (*at + 1).min(entries.len() - 1),
                keys::ROW_UP | keys::PICK_UP => *at = at.saturating_sub(1),
                keys::OPEN => {
                    let entry = entries.swap_remove(*at);
                    self.mode = Mode::Normal;
                    self.revert(entry);
                }
                keys::BACK | keys::CLOSE => self.mode = Mode::Normal,
                _ if stop => self.mode = Mode::Normal,
                _ => {}
            },
            Mode::Carry(_) => match letter(key.code) {
                KeyCode::Char(
                    c @ (keys::H | keys::J | keys::K | keys::L | keys::SHIFT_H | keys::SHIFT_L),
                ) => self.carry(c),
                keys::OPEN => self.drop_carried(),
                keys::BACK | keys::CLOSE => self.put_back(),
                _ if stop => self.put_back(),
                _ => {}
            },
            Mode::Broken(..) => match key.code {
                keys::OPEN | keys::LIB_EDIT | keys::LIB_BULK => {
                    if let Mode::Broken(writing, _) = std::mem::take(&mut self.mode) {
                        self.writing = Some(*writing);
                    }
                }
                _ if key.code == keys::BACK || stop => {
                    if let Mode::Broken(writing, _) = std::mem::take(&mut self.mode)
                        && let Some(steps) = writing.steps
                    {
                        self.mode = Mode::Steps(steps);
                    }
                }
                _ => {}
            },
            Mode::Steps(editor) => match editor.press(key, &self.base.zones) {
                Pressed::Stay => {
                    let event = editor.event.clone();
                    self.preview_workout(event);
                }
                Pressed::Keep => {
                    if let Mode::Steps(editor) = std::mem::take(&mut self.mode) {
                        self.local.remember(&editor.event, editor.linked());
                        self.keep(editor.event);
                    }
                }
                Pressed::Drop => {
                    let from = editor.from;
                    self.mode = Mode::Normal;
                    self.redraft();
                    self.return_to(from);
                }
                Pressed::Text => {
                    if let Mode::Steps(editor) = std::mem::take(&mut self.mode) {
                        let event = editor.event.clone();
                        self.writing = Some(Writing::new(event, Some(editor)));
                    }
                }
            },
        }
        true
    }

    fn edit_batch(&mut self, text: bool) {
        let (keys, locked) = self.targets();
        let events = keys
            .iter()
            .filter_map(|&k| self.planned(k))
            .collect::<Vec<_>>();
        if events.is_empty() {
            self.notice = self.skipped(0, locked.len());
        } else {
            self.start_batch(events, locked.len(), text);
        }
    }
    fn edit_workouts(&mut self, text: bool) {
        if text || self.selection.is_some() || self.focus != DAYS {
            return self.edit_batch(text);
        }

        if let Some(event) = self.single() {
            match Editor::new(event, self.at(), false) {
                Some(mut editor) => {
                    if let Some(link) = self.local.linked(&editor.event) {
                        editor.relink(link);
                    }
                    self.mode = Mode::Steps(Box::new(editor));
                }
                None => {
                    self.notice = Some(format!(
                        "No steps here · {} edits the text",
                        Action::Text.key()
                    ))
                }
            }
        }
    }

    fn scale(&mut self, percent: u32) {
        self.propose(Kind::Scale {
            percent,
            shorter: false,
        });
    }

    /// Opens the step editor on a workout of one easy step, on the cursor's day.
    pub fn start_empty(&mut self) {
        let from = self.at();
        let event = PlanEvent {
            key: PlanKey::New(Uuid::new_v4()),
            start: from.date.into(),
            sport: "Run".into(),
            name: DEFAULT_NAME.into(),
            ..PlanEvent::default()
        }
        .with_text(STEADY.into(), &self.base.zones);
        self.preview_workout(event.clone());
        if let Some(editor) = Editor::new(event, from, true) {
            self.mode = Mode::Steps(Box::new(editor));
        }
    }

    /// Shows the dashboard as edits would leave it.
    pub fn show_draft(&mut self, edits: Vec<Edit>) {
        let mut draft = self.draft.clone();
        draft.apply(self.at(), &self.base.events, edits);
        self.report = self.base.drafted(&draft.changes);
        self.clamp();
    }

    /// The same, with the cursor on the first of them.
    pub fn preview(&mut self, edits: Vec<Edit>) {
        let first = edits[0].0;
        self.show_draft(edits);
        self.seek(first);
    }

    pub fn selected_days(&self) -> Vec<usize> {
        if let Some(marked) = self.marked() {
            return marked.iter().copied().collect();
        }
        let (start, end) = self.span();
        (start..=end).collect()
    }

    /// Keep the anchor fixed while previewing a range, even when selected backwards.
    fn workout_edits(&self, event: &PlanEvent) -> Vec<Edit> {
        if self.selection.is_none() {
            return vec![(event.key, Some(event.clone()))];
        }
        let days = self.selected_days();
        let anchor = if days.contains(&self.day) {
            self.day
        } else {
            days[0]
        };
        days.into_iter()
            .map(|day| {
                let key = if day == anchor {
                    event.key
                } else {
                    PlanKey::New(Uuid::new_v4())
                };
                let mut plan = copy(event, key);
                plan.start = self.report.date(day).and_time(event.start.time());
                (key, Some(plan))
            })
            .collect()
    }

    pub fn preview_workout(&mut self, event: PlanEvent) {
        let edits = self.workout_edits(&event);
        if self.selection.is_some() {
            self.show_draft(edits);
        } else {
            self.preview(edits);
        }
    }

    pub fn keep(&mut self, event: PlanEvent) {
        let edits = self.workout_edits(&event);
        for (key, _) in &edits {
            if *key != event.key {
                self.local.copy_link(&event, *key);
            }
        }
        let total = edits.len();
        self.selection = None;
        self.edit(edits);
        self.seek(event.key);
        if total > 1 {
            self.notice = Some(format!(
                "Added {} to {total} days · {UNDO} undo",
                event.name
            ));
        }
    }

    /// The workout under the cursor, if it can be changed.
    fn single(&mut self) -> Option<PlanEvent> {
        if self.selection.is_some() {
            self.notice = Some(format!(
                "Use {} to edit the selection or {BACK} for one workout",
                Action::Text.key()
            ));
            return None;
        }
        let (open, locked) = self.targets();
        self.notice = self.skipped(open.len(), locked.len());
        self.planned(*open.first()?)
    }

    /// Takes in what came out of the editor: no text means nothing was changed.
    pub fn written(&mut self, writing: Writing, result: Result<Option<String>, String>) {
        if matches!(self.mode, Mode::Manage(_)) {
            return self.template_written(result);
        }
        if matches!(self.mode, Mode::Batch(_)) {
            return self.batch_written(result);
        }
        let Writing { event, steps, .. } = writing;
        let text = match result {
            Ok(Some(text)) => text,
            other => {
                let failed = |err| format!("Couldn't edit the workout: {err}");
                self.notice = other.err().map(failed);
                self.mode = steps.map_or(Mode::Normal, Mode::Steps);
                return;
            }
        };
        let (line, problem) = match event.read_file(&text, &self.base.zones) {
            Ok(event) if self.report.day_index(event.day()).is_some() => {
                let Some(steps) = steps else {
                    self.selection = None;
                    return self.keep(event);
                };
                // Without steps there is no table to go back to.
                let Some(editor) = steps.resume(event.clone()) else {
                    return self.keep(event);
                };
                self.mode = Mode::Steps(Box::new(editor));
                self.preview_workout(event);
                return;
            }
            Ok(_) => (2, PAST.into()),
            Err(problem) => (problem.line, problem.to_string()),
        };
        self.mode = Mode::Broken(
            Box::new(Writing {
                event,
                text,
                steps,
                line,
            }),
            problem,
        );
    }

    /// Days a movement key stands for in the panel the cursor is in.
    fn stride(&self, c: char, weeks: bool) -> i64 {
        let sign = if matches!(c, keys::H | keys::K | keys::SHIFT_H | keys::WEEK_BACK) {
            -1
        } else {
            1
        };
        let days = match c {
            _ if weeks || self.focus != DAYS => 7,
            keys::SHIFT_H | keys::SHIFT_L | keys::WEEK_BACK | keys::WEEK_AHEAD => 7,
            keys::J | keys::K if self.settings.cards => self.columns.clamp(1, 7) as i64,
            _ => 1,
        };
        sign * days
    }

    fn extend(&mut self, c: char) {
        let weeks = self.selection.as_ref().is_some_and(|s| s.weeks);
        let day = self.day as i64 + self.stride(c, weeks);
        if let Ok(day) = usize::try_from(day)
            && day < self.report.days.len()
        {
            self.go(day);
        }
        self.show();
    }

    /// Scrolls to the cursor.
    pub(crate) fn show(&mut self) {
        self.reveal = Some(if self.focus == 0 {
            Reveal::Week
        } else {
            Reveal::Panel
        });
    }

    /// First and last selected day; without a selection the cursor's day, or its week on the
    /// overview.
    pub fn span(&self) -> (usize, usize) {
        if let Some(set) = self.marked() {
            return (
                *set.first().unwrap_or(&self.day),
                *set.last().unwrap_or(&self.day),
            );
        }
        let anchor = self.selection.as_ref().map_or(self.day, |s| s.anchor);
        let (a, b) = (anchor.min(self.day), anchor.max(self.day));
        if self.focus != DAYS || self.selection.as_ref().is_some_and(|s| s.weeks) {
            (a / 7 * 7, b / 7 * 7 + 6)
        } else {
            (a, b)
        }
    }

    pub fn marked(&self) -> Option<&std::collections::BTreeSet<usize>> {
        self.selection.as_ref()?.marked.as_ref()
    }
    fn yank(&mut self) {
        let (open, locked) = self.targets();
        let keys: Vec<PlanKey> = open.into_iter().chain(locked).collect();
        self.notice = Some(match self.take(&keys) {
            0 => "No planned workout here".into(),
            1 => format!("Yanked {}", self.name(keys[0])),
            n => {
                let events = &self.register.as_ref().unwrap().events;
                let time = crate::days::clock(events.iter().map(|e| e.metrics.secs).sum());
                let load: Option<f64> = events.iter().map(|e| e.metrics.load).sum();
                format!(
                    "Yanked {n} workouts · {time} · L{}",
                    load.map_or("?".into(), |l| format!("{l:.0}"))
                )
            }
        });
        self.selection = None;
    }

    /// Fills the register, unless there is nothing to take.
    fn take(&mut self, keys: &[PlanKey]) -> usize {
        let events: Vec<PlanEvent> = keys.iter().filter_map(|&k| self.planned(k)).collect();
        let count = events.len();
        if count > 0 {
            self.register = Some(Register {
                weeks: self.focus != DAYS || self.selection.as_ref().is_some_and(|s| s.weeks),
                start: self.report.date(self.span().0),
                events,
            });
        }
        count
    }

    /// A workout as drafted.
    pub fn planned(&self, key: PlanKey) -> Option<PlanEvent> {
        self.draft.event(&self.base.events, key).cloned()
    }

    fn name(&self, key: PlanKey) -> String {
        self.planned(key).map_or(String::new(), |e| e.name)
    }

    /// Adds the register next to what is there: from the cursor's day on, or weekday to weekday
    /// when whole weeks were taken or the cursor is on one.
    fn paste(&mut self) {
        let Some(register) = &self.register else {
            self.notice = Some("Nothing yanked".into());
            return;
        };
        let monday = self.day / 7 * 7;
        let start = if register.weeks {
            monday
        } else if self.focus != DAYS {
            monday + register.start.weekday().num_days_from_monday() as usize
        } else {
            self.day
        };
        let mut starts = vec![start];
        if self.selection.is_some() && self.focus == DAYS {
            if register.events.iter().any(|e| e.day() != register.start) || register.weeks {
                self.notice = Some("Yank a single day to paste across selected days".into());
                return;
            }
            starts = self.selected_days();
            if starts.is_empty() {
                self.notice = Some("Mark destinations first".into());
                return;
            }
        }
        let edits: Vec<Edit> = starts
            .iter()
            .flat_map(|&destination| {
                let shift = self.report.date(destination) - register.start;
                register.events.iter().map(move |event| {
                    let key = PlanKey::New(Uuid::new_v4());
                    let start = event.start + shift;
                    (
                        key,
                        Some(PlanEvent {
                            start,
                            ..copy(event, key)
                        }),
                    )
                })
            })
            .collect();
        if !self.fits(&edits) {
            self.notice = Some(PAST.into());
            return;
        }
        for (src, (key, _)) in register.events.iter().cycle().zip(&edits) {
            self.local.copy_link(src, *key);
        }
        // The cursor stays where the paste began, so pasting again lands on the same days.
        let first = edits[0].0;
        let here = starts[0] == self.day && register.events[0].day() == register.start;
        self.notice = Some(match edits.len() {
            1 => format!("Pasted {}", register.events[0].name),
            n => format!("Pasted {n} workouts"),
        });
        self.edit(edits);
        if here {
            self.seek(first);
        }
        self.last = Some(Repeat::Paste);
        self.selection = None;
    }

    /// Whether every workout lands on a loaded day.
    pub fn fits(&self, edits: &[Edit]) -> bool {
        edits
            .iter()
            .filter_map(|(_, event)| event.as_ref())
            .all(|event| self.report.day_index(event.day()).is_some())
    }

    /// Puts the cursor on a workout; on the overview the week is enough.
    pub(crate) fn seek(&mut self, key: PlanKey) {
        let found = self
            .report
            .calendar
            .iter()
            .enumerate()
            .find_map(|(i, day)| {
                let plan = day.plans.iter().position(|p| p.key == key)?;
                let pair = day.pairs().iter().position(|p| p.1 == Some(plan))?;
                Some((i, pair))
            });
        if let Some((day, pair)) = found {
            (self.day, self.pair) = (day, pair);
        }
        self.show();
    }

    fn pick_up(&mut self) {
        let (keys, locked) = self.targets();
        self.notice = self.skipped(keys.len(), locked.len());
        let events: Vec<PlanEvent> = keys.iter().filter_map(|&k| self.planned(k)).collect();
        if !events.is_empty() {
            let from = self.at();
            self.selection = None;
            self.mode = Mode::Carry(Carry {
                events,
                days: 0,
                from,
            });
        }
    }

    fn carry(&mut self, c: char) {
        let step = self.stride(c, false);
        let Mode::Carry(carry) = &self.mode else {
            return;
        };
        let days = carry.days + step;
        let edits = carry.edits(days);
        if !self.fits(&edits) {
            self.notice = Some(PAST.into());
            return;
        }
        if let Mode::Carry(carry) = &mut self.mode {
            carry.days = days;
        }
        self.preview(edits);
    }

    fn drop_carried(&mut self) {
        let Mode::Carry(carry) = std::mem::take(&mut self.mode) else {
            return;
        };
        let edits = carry.edits(carry.days);
        let first = edits[0].0;
        self.draft.apply(carry.from, &self.base.events, edits);
        self.redraft();
        self.seek(first);
        self.notice = Some(format!(
            "Moved {} · {UNDO} undo",
            count(carry.events.len(), "workout")
        ));
    }

    fn put_back(&mut self) {
        if let Mode::Carry(carry) = std::mem::take(&mut self.mode) {
            self.redraft();
            self.return_to(carry.from);
        }
    }

    pub fn return_to(&mut self, at: At) {
        if let Some(day) = self.report.day_index(at.date) {
            (self.day, self.pair) = (day, at.pair);
        }
        self.clamp();
        self.show();
    }

    /// Runs an operation from the palette; false ends the program.
    fn run(&mut self, action: Action) -> bool {
        match action {
            Action::Manage => self.manage(),
            Action::New => self.pick_template(),
            Action::Blank => self.start_empty(),
            Action::Yank => self.yank(),
            Action::Paste => self.paste(),
            Action::Steps => self.edit_workouts(false),
            Action::Text => self.edit_workouts(true),
            Action::Rename => {
                if let Some(event) = self.single() {
                    let name = event.name.clone().into();
                    self.mode = Mode::Rename(Box::new(event), name);
                }
            }
            Action::Scale => self.scale(90),
            Action::Adjust(change) => {
                self.edit_batch(false);
                if let Mode::Batch(b) = &mut self.mode {
                    b.adjust(change, &self.base.zones);
                }
            }
            Action::Progress => self.propose(Kind::Progress),
            Action::Build => self.build_block(),
            Action::Compare => self.compare(),
            Action::Swap => self.pick_week(false),
            Action::CopyTo => self.pick_week(true),
            Action::Move => self.pick_up(),
            Action::Delete => self.delete(),
            Action::Save => self.save_template(),
            Action::Review => self.review(Write::Review),
            Action::Send => self.review(Write::Send),
            Action::SendQuit if self.draft.changes.is_empty() => return false,
            Action::SendQuit => self.review(Write::SendQuit),
            Action::Quit => return self.quit(),
            Action::QuitNow => return false,
            Action::Revert => match journal::path()
                .map(|path| journal::history(&path, &self.base.athlete, &self.base.events))
            {
                Some(Ok(entries)) if !entries.is_empty() => {
                    self.mode = Mode::Reverts(entries.into_iter().rev().collect(), 0);
                }
                Some(Err(err)) => self.notice = Some(format!("Couldn't read the journal: {err}")),
                _ => self.notice = Some("Nothing sent yet".into()),
            },
        }
        true
    }

    /// Opens the review and checks in the background what changed on the website.
    fn review(&mut self, write: Write) {
        if self.draft.changes.is_empty() {
            self.notice = Some("Nothing to send".into());
            return;
        }
        let id = Uuid::new_v4();
        self.mode = Mode::Review(Review {
            id,
            at: 1,
            folds: Default::default(),
            check: Check::Waiting,
            conflicts: Conflicts::new(),
            sending: None,
            write,
        });
        self.job = Some(Job::Check(id, self.draft.changes.clone()));
    }

    fn press_review(&mut self, key: KeyEvent, stop: bool) {
        let Mode::Review(review) = &mut self.mode else {
            return;
        };
        if review.sending.is_some() {
            return;
        }
        if review.inline() {
            if matches!(key.code, keys::BACK | keys::CLOSE) || stop {
                self.mode = Mode::Normal;
            }
            return;
        }
        let changes = &self.draft.changes;
        let rows = sheet::review(
            &self.base,
            &self.report,
            changes,
            &review.conflicts,
            &review.folds,
        );
        match key.code {
            keys::DETAILS | keys::FOLD => {
                let Some((header, date)) = rows
                    .iter()
                    .enumerate()
                    .take(review.at + 1)
                    .rev()
                    .find_map(|(i, row)| Some((i, row.1.week?)))
                else {
                    return;
                };
                if key.code == keys::FOLD || review.at == header {
                    if review
                        .conflicts
                        .keys()
                        .any(|k| sheet::monday(&changes[k]) == date)
                    {
                        return;
                    }
                    if !review.folds.closed.remove(&date) {
                        review.folds.closed.insert(date);
                    }
                    review.at = header;
                } else if let Some(k) = rows.get(review.at).and_then(|r| r.0)
                    && !review.folds.open.remove(&k)
                {
                    review.folds.open.insert(k);
                }
            }
            keys::ROW_DOWN | keys::PICK_DOWN => review.at = (review.at + 1).min(rows.len() - 1),
            keys::ROW_UP | keys::PICK_UP => review.at = review.at.saturating_sub(1),
            keys::OURS | keys::THEIRS if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                let ours = key.code == keys::OURS;
                let key = rows.get(review.at).and_then(|r| r.0);
                if ours
                    && key.is_some_and(|k| {
                        review
                            .conflicts
                            .get(&k)
                            .and_then(Option::as_ref)
                            .is_some_and(|e| e.paired)
                    })
                {
                    return;
                }
                let Some((key, theirs)) = key.and_then(|k| review.conflicts.remove_entry(&k))
                else {
                    return;
                };
                // The server's version is what the rest of the draft builds on from here.
                self.base.events.retain(|e| e.key != key);
                self.base.events.extend(theirs.clone());
                self.draft.resolve(key, theirs, ours);
                let next = sheet::review(
                    &self.base,
                    &self.report,
                    &self.draft.changes,
                    &review.conflicts,
                    &review.folds,
                );
                review.at = next_conflict(&next, &review.conflicts).unwrap_or(0);
                self.refresh = Refresh::Requested;
                self.redraft();
                if self.draft.changes.is_empty() {
                    self.mode = Mode::Normal;
                    self.notice = Some("Nothing left to send".into());
                }
            }
            keys::SEND => match review.check {
                Check::Done if review.conflicts.is_empty() => {
                    self.send_draft();
                }
                Check::Failed(_) => {
                    let write = review.write;
                    self.review(write);
                }
                _ => {}
            },
            keys::BACK | keys::CLOSE => self.mode = Mode::Normal,
            _ if stop => self.mode = Mode::Normal,
            _ => {}
        }
    }

    fn send_draft(&mut self) {
        if let Mode::Review(review) = &mut self.mode {
            let changes = &self.draft.changes;
            review.sending = Some((0, changes.len()));
            self.job = Some(Job::Send(changes.clone()));
        }
    }

    /// Takes in which of the draft's workouts changed on the website too.
    pub fn checked_for(&mut self, id: Uuid, result: Result<Conflicts, String>) {
        if matches!(&self.mode,Mode::Review(r) if r.id==id && matches!(r.check,Check::Waiting)) {
            self.checked(result);
        }
    }
    pub fn checked(&mut self, result: Result<Conflicts, String>) {
        let Mode::Review(review) = &mut self.mode else {
            return;
        };
        match result {
            Ok(conflicts) => {
                review.check = Check::Done;
                if conflicts.is_empty() {
                    if review.write != Write::Review {
                        self.send_draft();
                    }
                    return;
                }
                review.folds.closed.clear();
                review.conflicts = conflicts;
                let changes = &self.draft.changes;
                let rows = sheet::review(
                    &self.base,
                    &self.report,
                    changes,
                    &review.conflicts,
                    &review.folds,
                );
                review.at = next_conflict(&rows, &review.conflicts).unwrap_or(review.at);
            }
            Err(err) => review.check = Check::Failed(err),
        }
    }

    pub fn progress(&mut self, done: usize) {
        if let Mode::Review(review) = &mut self.mode
            && let Some((n, _)) = &mut review.sending
        {
            *n = done;
        }
    }

    /// Takes in the result of a send; false when the program was to end with it.
    pub fn sent(&mut self, sent: Sent) -> bool {
        let total = self.draft.changes.len();
        let leave = matches!(&self.mode, Mode::Review(review) if review.write == Write::SendQuit);
        self.mode = Mode::Normal;
        let done: Changes = sent.outcome.sent.into_iter().collect();
        if !done.is_empty() {
            // What was sent is the plan now, with its effect on Form, until the refresh lands.
            let mut base = self.base.drafted(&done);
            base.events.retain(|e| !done.contains_key(&e.key));
            base.events
                .extend(done.values().filter_map(|c| c.now.clone()));
            self.base = base.drafted(&Changes::new());
            self.draft.sent(done.keys().copied());
            self.redraft();
            self.refresh = Refresh::Requested;
        }
        let revert = Action::Revert.command();
        let write = Action::Send.command();
        let error = sent.outcome.error.or_else(|| {
            (!self.draft.changes.is_empty() || done.len() != total)
                .then(|| "Missing confirmation from Intervals.icu".into())
        });
        let mut notice = match error {
            None if leave && sent.journal.is_none() => return false,
            None => format!(
                "Sent {} · {revert} undoes {}",
                count(total, "change"),
                if total == 1 { "it" } else { "them" }
            ),
            Some(err) => format!(
                "Sent {} of {total} · {err} · the rest is still in your draft · {write} retries",
                done.len()
            ),
        };
        if let Some(err) = sent.journal {
            notice += &format!(" · couldn't write the journal, so {revert} won't list this: {err}");
        }
        self.notice = Some(notice);
        true
    }

    /// Loads the reversal of an earlier send as a draft, which then goes through the same
    /// review and conflict check as any other.
    fn revert(&mut self, entry: Entry) {
        if entry
            .changes
            .iter()
            .filter_map(|c| c.now.as_ref())
            .any(|e| self.draft.changes.contains_key(&e.key))
        {
            self.notice = Some("Revert overlaps unsent edits · send or undo them first".into());
            return;
        }
        let mut after: Vec<PlanEvent> = Vec::new();
        let mut edits: Vec<Edit> = Vec::new();
        let mut days = Vec::new();
        for change in entry.changes {
            if change.now.as_ref().is_some_and(|e| {
                self.base
                    .calendar
                    .iter()
                    .flat_map(|d| &d.plans)
                    .any(|p| p.key == e.key && p.locked)
            }) {
                self.notice = Some("Already run, left locked".into());
                continue;
            }
            days.extend(change.shown().map(PlanEvent::day));
            edits.push(match (change.base, &change.now) {
                (Some(base), Some(now)) => {
                    let key = now.key;
                    (key, Some(PlanEvent { key, ..base }))
                }
                (Some(base), None) => {
                    let key = PlanKey::New(Uuid::new_v4());
                    (key, Some(copy(&base, key)))
                }
                (None, Some(now)) => (now.key, None),
                (None, None) => continue,
            });
            after.extend(change.now);
        }
        let at = self.at();
        if self.draft.apply(at, &after, edits) {
            self.redraft();
            let first = days.into_iter().min();
            if let Some(day) = first.and_then(|date| self.report.day_index(date)) {
                self.go(day);
                self.show();
            }
            self.notice = Some(format!(
                "Loaded as a draft · {} sends it · {UNDO} drops it",
                Action::Send.command()
            ));
        }
    }

    /// The planned workouts an operation works on, and those it leaves alone because they have
    /// been run: the selection, the one under the cursor, or on the overview the whole week.
    pub fn targets(&self) -> (Vec<PlanKey>, Vec<PlanKey>) {
        let single = self.focus == DAYS && self.selection.is_none();
        let (first, last) = self.span();
        let mut plans: Vec<&Planned> = Vec::new();
        for index in first..=last {
            if self.marked().is_some_and(|set| !set.contains(&index)) {
                continue;
            }
            let day = &self.report.calendar[index];
            let pair = day.pairs().get(self.pair).and_then(|p| p.1);
            let picked = |i: usize| !single || pair == Some(i);
            plans.extend(
                (day.plans.iter().enumerate())
                    .filter(|&(i, p)| p.mark != Mark::Deleted && picked(i))
                    .map(|(_, p)| p),
            );
        }
        let (locked, open): (Vec<&Planned>, _) = plans.into_iter().partition(|p| p.locked);
        let keys = |plans: Vec<&Planned>| plans.iter().map(|p| p.key).collect();
        (keys(open), keys(locked))
    }

    /// Says what an operation had to leave alone.
    pub fn skipped(&self, open: usize, locked: usize) -> Option<String> {
        let single = self.focus == DAYS && self.selection.is_none();
        match (open, locked) {
            (0, 0) => Some("No planned workout here".into()),
            (0, 1) if single => Some(format!(
                "Already run, so it's locked · {} still copies it",
                Action::Yank.key()
            )),
            (_, 0) => None,
            (_, 1) => Some("1 already run, left as it is".into()),
            (_, n) => Some(format!("{n} already run, left as they are")),
        }
    }

    fn delete(&mut self) {
        let (keys, locked) = self.targets();
        self.notice = self.skipped(keys.len(), locked.len());
        if keys.is_empty() {
            return;
        }
        if self.notice.is_none() {
            self.notice = Some(format!(
                "Deleted {} · {UNDO} undo",
                if keys.len() == 1 {
                    self.name(keys[0])
                } else {
                    count(keys.len(), "workout")
                }
            ));
        }
        self.take(&keys);
        self.edit(keys.iter().map(|&key| (key, None)).collect());
        self.last = Some(Repeat::Delete);
        self.selection = None;
    }

    pub fn at(&self) -> At {
        At {
            date: self.report.date(self.day),
            pair: self.pair,
        }
    }

    /// One undo step. Returns whether the draft changed.
    pub fn edit(&mut self, edits: Vec<Edit>) -> bool {
        let at = self.at();
        let changed = self.draft.apply(at, &self.base.events, edits);
        if changed {
            self.redraft();
        }
        changed
    }

    pub fn redraft(&mut self) {
        self.report = self.base.drafted(&self.draft.changes);
        self.clamp();
    }

    /// Undoes or redoes a step and goes to where it was made.
    pub fn travel(&mut self, undo: bool) {
        let at = if undo {
            self.draft.undo()
        } else {
            self.draft.redo()
        };
        let Some(at) = at else {
            self.notice = Some(format!("Nothing to {}", if undo { "undo" } else { "redo" }));
            return;
        };
        self.redraft();
        self.return_to(at);
        self.notice = Some(if undo {
            format!("Undone · {REDO} redo")
        } else {
            format!("Redone · {UNDO} undo")
        });
        self.selection = None;
    }

    /// The footer's lines about the plan: the draft, then whatever is being asked or typed.
    /// Without the latter, `true` lets the usual keys follow.
    pub fn plan_footer(&self) -> (Vec<Line<'static>>, bool) {
        let changes = self.draft.changes.len();
        let bold = |text: String| Span::styled(text, Style::new().fg(ORANGE).bold());
        let mut lines = Vec::new();
        if let Mode::Review(review) = &self.mode
            && review.inline()
        {
            return (
                vec![Line::from(vec![
                    ui::badge("WRITE", ui::EASY),
                    Span::raw(format!(" {}", review.progress_text())),
                ])],
                false,
            );
        }
        if matches!(self.mode, Mode::Recover) {
            return (
                vec![Line::from(vec![
                    ui::badge("RESTORE", ui::ACTUAL),
                    Span::raw(format!(
                        " {changes} unsent · {} undo · {} redo · {}",
                        self.draft.history().0,
                        self.draft.history().1,
                        keys::hints(keys::Scope::Recovery)
                    )),
                ])],
                false,
            );
        }
        let mut kinds = [0; 4];
        for c in self.draft.changes.values() {
            kinds[match c.mark() {
                Mark::New => 0,
                Mark::Changed | Mark::None => 1,
                Mark::Moved => 2,
                Mark::Deleted => 3,
            }] += 1;
        }
        let summary = ["+", "~", "↷", "-"]
            .into_iter()
            .zip(kinds)
            .filter(|(_, n)| *n > 0)
            .map(|(s, n)| format!("{s}{n}"))
            .collect::<Vec<_>>()
            .join(" ");
        if let Some(impact) = self.impact() {
            lines.push(impact);
        } else if changes > 0 && !matches!(self.mode, Mode::Quit) {
            let hint = if matches!(self.mode, Mode::Normal) {
                format!(
                    " · {} send · {} review · {UNDO} undo",
                    Action::Send.command(),
                    Action::Review.key()
                )
            } else {
                String::new()
            };
            lines.push(Line::from(vec![
                if matches!(self.mode, Mode::Review(_)) {
                    ui::badge("REVIEW", ui::EASY)
                } else {
                    ui::badge("DRAFT", ORANGE)
                },
                Span::raw(format!(
                    " {}{} · {summary}{hint}",
                    count(changes, "change"),
                    self.effect()
                )),
            ]));
        }
        match &self.mode {
            Mode::Normal => match &self.notice {
                Some(notice) => lines.push(Line::from(bold(format!(" {notice}")))),
                None if self.selection.is_some() => lines.push(self.selected()),
                None => return (lines, true),
            },
            Mode::Carry(carry) => {
                let what = match &carry.events[..] {
                    [one] => one.name.clone(),
                    more => count(more.len(), "workout"),
                };
                let mut spans = vec![
                    ui::badge("MOVE", ui::ACTUAL),
                    bold(format!(
                        " · Moving {what} → {} ",
                        self.report.date(self.day).format("%a %d")
                    )),
                ];
                spans.push(Span::raw(match &self.notice {
                    Some(notice) => format!(" {notice}"),
                    None => format!(" {LEFT}{ROW_DOWN}{ROW_UP}{RIGHT} {EARLIER}{LATER} carry · {OPEN} drop · {BACK} put back"),
                }));
                lines.push(Line::from(spans));
            }
            Mode::Manage(m) => lines.push(m.footer()),
            Mode::Batch(b) => lines.push(b.footer()),
            Mode::Steps(editor) => lines.push(Line::from(match &self.notice {
                Some(notice) => vec![bold(format!(" {notice}"))],
                None => editor.footer(),
            })),
            Mode::Broken(_, problem) => lines.push(Line::from(vec![
                bold(format!(" {problem} ")),
                Span::raw(format!(" {OPEN} edit again · {BACK} drop the edit")),
            ])),
            Mode::Quit => lines.push(Line::from(vec![
                ui::badge("QUIT", HARD),
                bold(format!(" {} ", count(changes, "unsent change"))),
                Span::raw(format!(" {}", keys::hints(keys::Scope::Quit))),
            ])),
            Mode::Rename(_, _) => {
                let mut spans = vec![ui::badge("NAME", ui::PLAN), Span::raw(" ")];

                let hint = self
                    .notice
                    .clone()
                    .unwrap_or_else(|| format!("{OPEN} rename · {BACK} back"));
                spans.push(Span::styled(format!("  {hint}"), MUTED));
                lines.push(Line::from(spans));
            }
            Mode::Propose(_) | Mode::Week(_) => {
                lines.push(Line::from(vec![
                    ui::badge("PREVIEW", ui::PLAN),
                    Span::raw(operations::footer(&self.mode)),
                ]));
            }
            Mode::Build(b) => lines.push(Line::from(vec![
                ui::badge("BLOCK", ui::PLAN),
                Span::raw(b.footer()),
            ])),
            Mode::Compare(c) => lines.push(Line::from(vec![
                ui::badge("COMPARE", ui::PLAN),
                Span::raw(c.footer()),
            ])),
            Mode::Command(_) => lines.push(Line::from(ui::badge("COMMAND", ui::ACTUAL))),
            Mode::Pick(_) => lines.push(Line::from(ui::badge("PICK", ui::PLAN))),
            Mode::Save(_) => lines.push(Line::from(ui::badge("LIBRARY", ui::EASY))),
            Mode::Reverts(..) => lines.push(Line::from(ui::badge("REVERT", ORANGE))),
            Mode::Review(_) | Mode::Recover => {}
        }
        (lines, false)
    }

    fn selected(&self) -> Line<'static> {
        let (first, last) = self.span();
        if let Some(set) = self.marked() {
            let hint = if set.contains(&self.day) {
                if set.len() == 1 {
                    format!(
                        "{} ✓ · move + {TOGGLE_DAY}",
                        self.report.date(self.day).format("%a %d")
                    )
                } else {
                    format!("{} · {TOGGLE_DAY} unmark", count(set.len(), "day"))
                }
            } else {
                format!("{} · {TOGGLE_DAY} mark", count(set.len(), "day"))
            };
            return Line::from(vec![
                ui::badge("MARK", ui::FATIGUE),
                Span::styled(format!(" {hint} "), ui::ACCENT),
                Span::raw(format!(
                    "· {} new  {PASTE} paste  {LIB_EDIT} edit  {YANK} yank  {DELETE} del  {BACK}",
                    Action::New.key()
                )),
            ]);
        }
        let days = last + 1 - first;
        if self.focus == 0 && days == 7 {
            return Line::from(vec![
                ui::badge("VISUAL", ui::FATIGUE),
                Span::styled(" 1 week ", ui::ACCENT),
                Span::raw(format!(
                    "· {TOGGLE_DAY} mark days · {} new · {LIB_EDIT} edit · {YANK} yank · {DELETE} delete · {BACK}",
                    Action::New.key()
                )),
            ]);
        }
        let size = if self.selection.as_ref().is_some_and(|s| s.weeks) {
            count(days / 7, "week")
        } else {
            count(days, "day")
        };
        Line::from(vec![
            ui::badge("VISUAL", ui::FATIGUE),
            Span::styled(
                format!(
                    " {size} · {} → {} ",
                    self.report.date(first).format("%a %d"),
                    self.report.date(last).format("%a %d")
                ),
                Style::new().fg(ui::FATIGUE).bold(),
            ),
            Span::raw(format!(
                "· {} new · {LIB_EDIT} edit · {YANK} yank · {DELETE} del · {} move · {BACK}",
                Action::New.key(),
                Action::Move.key()
            )),
        ])
    }

    /// What the draft does to the week under the cursor.
    fn effect(&self) -> String {
        let week = self.day / 7;
        let (old, new) = (&self.base.weeks[week], &self.report.weeks[week]);
        let mut out = String::new();
        let (a, b) = (old.plan.show_load(), new.plan.show_load());
        if a != b {
            out += &format!(" · load {a} → {b}");
        }
        if let Some((day, a, b)) = crate::impact::form_change(&self.base, &self.report, week)
            && a != Some(b)
        {
            let day = self.report.date(day).format("%a");
            let a = a.map_or("?".into(), signed);
            out += &format!(" · Form {day} {a} → {}", signed(b));
        }
        out
    }

    /// Draws what is open over the dashboard.
    pub fn draw_mode(&self, buf: &mut Buffer, area: Rect) {
        match &self.mode {
            Mode::Rename(e, input) => {
                let title = format!("Rename · {} · {}", e.day().format("%a %d %b"), e.name);
                let inner = sheet::frame(
                    buf,
                    area,
                    (&title, &format!("{OPEN} keep · {BACK} cancel")),
                    3,
                );
                draw_input(buf, inner, input);
            }
            Mode::Review(review) if !review.inline() => self.draw_review(review, buf, area),
            Mode::Review(_) => {}
            Mode::Command(palette) => palette.draw(buf, area),
            Mode::Propose(proposal) => self.draw_proposal(proposal, buf, area),
            Mode::Build(b) => b.draw(self, buf, area),
            Mode::Compare(c) => c.draw(self, buf, area),
            Mode::Week(pick) => self.draw_weeks(pick, buf, area),
            Mode::Pick(picker) => self.draw_picker(picker, buf, area),
            Mode::Save(save) => self.draw_save(save, buf, area),
            Mode::Manage(m) => m.draw(self, buf, area),
            Mode::Batch(b) => b.draw(self, buf, area),
            Mode::Steps(editor) => editor.draw(&self.base.zones, buf, area),
            Mode::Reverts(entries, at) => {
                let rows: Vec<Row> = entries
                    .iter()
                    .map(|entry| {
                        let names: Vec<&str> = entry
                            .changes
                            .iter()
                            .filter_map(|c| Some(c.shown()?.name.as_str()))
                            .collect();
                        Row::new(vec![
                            Span::raw(format!("{}  ", entry.at.format("%a %m-%d %H:%M"))),
                            Span::styled(names.join(", "), MUTED),
                        ])
                        .right(count(entry.changes.len(), "change"))
                    })
                    .collect();
                let keys =
                    format!("{OPEN} load as a draft · {ROW_DOWN}/{ROW_UP} move · {BACK} back");
                sheet::draw(buf, area, ("Take back", &keys), &rows, *at, true);
            }
            _ => {}
        }
    }

    fn draw_review(&self, review: &Review, buf: &mut Buffer, area: Rect) {
        let changes = &self.draft.changes;
        let list = sheet::review(
            &self.base,
            &self.report,
            changes,
            &review.conflicts,
            &review.folds,
        );
        let already_deleted = list.get(review.at).and_then(|r| r.0).is_some_and(|k| {
            changes[&k].now.is_none() && matches!(review.conflicts.get(&k), Some(None))
        });
        let list_locked = list
            .get(review.at)
            .and_then(|r| r.0)
            .and_then(|k| review.conflicts.get(&k))
            .and_then(Option::as_ref)
            .is_some_and(|e| e.paired);
        let mut rows: Vec<Row> = list.into_iter().map(|r| r.1).collect();
        let keys = match (&review.check, review.sending) {
            (_, Some(_)) | (Check::Waiting, _) => review.progress_text(),
            (Check::Failed(err), _) => {
                rows.push(Row::default());
                rows.push(sheet::warning(err, HARD));
                format!("{OPEN} try again · {BACK} back")
            }
            _ if !review.conflicts.is_empty() => {
                rows.push(Row::default());
                rows.push(sheet::warning("Changed on Intervals.icu too", HARD));
                if already_deleted {
                    format!("Already deleted · {THEIRS} dismiss change · {BACK} back")
                } else if list_locked {
                    format!("Completed · {THEIRS} keep server version · {BACK} back")
                } else {
                    format!(
                        "{OURS} keep yours · {THEIRS} take theirs · {ROW_DOWN}/{ROW_UP} move · {BACK} back"
                    )
                }
            }
            _ => {
                let hints = keys::hints(keys::Scope::Review);
                let hints = if review.write == Write::SendQuit {
                    hints.replacen("send", "send and quit", 1)
                } else {
                    hints
                };
                format!("{hints} · {ROW_DOWN}/{ROW_UP} scroll · {BACK} back")
            }
        };
        // What went wrong has to be seen, wherever the list is scrolled to.
        let at = match review.check {
            Check::Failed(_) => rows.len() - 1,
            _ => review.at,
        };
        let title = format!("Send to Intervals.icu · {}", count(changes.len(), "change"));
        sheet::draw(buf, area, (&title, &keys), &rows, at, at == review.at);
    }
}

fn next_conflict(rows: &[(Option<PlanKey>, Row)], conflicts: &Conflicts) -> Option<usize> {
    rows.iter()
        .position(|(key, _)| key.is_some_and(|k| conflicts.contains_key(&k)))
}

impl Carry {
    fn edits(&self, days: i64) -> Vec<Edit> {
        let shift = TimeDelta::days(days);
        let moved = |event: &PlanEvent| PlanEvent {
            start: event.start + shift,
            ..event.clone()
        };
        let edit = |event: &PlanEvent| (event.key, Some(moved(event)));
        self.events.iter().map(edit).collect()
    }
}

/// The same workout as a fresh, unlocked plan of its own.
pub fn copy(event: &PlanEvent, key: PlanKey) -> PlanEvent {
    PlanEvent {
        key,
        paired: false,
        updated: None,
        uid: None,
        ..event.clone()
    }
}
