//! Editing the plan from the dashboard: the draft, its keys, and sending it.

use ratatui::{
    buffer::Buffer,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::Rect,
    style::Style,
    text::{Line, Span},
};
use tui_input::{Input, InputRequest};
use uuid::Uuid;

use crate::{
    api::Outcome,
    data::{Planned, Report},
    draft::{At, Changes, Edit, Mark},
    interactive::{Refresh, Reveal, View},
    journal::{self, Entry},
    sheet::{self, Conflicts, Row},
    ui::{DAYS, HARD, MUTED, ORANGE, signed},
    workout::{PlanEvent, PlanKey},
};

/// What the keys go to.
#[derive(Default)]
pub enum Mode {
    #[default]
    Normal,
    /// Quitting waits for a decision about unsent changes.
    Quit,
    Command(Input),
    Review(Review),
    /// Earlier sends, newest first, to take one back.
    Reverts(Vec<Entry>, usize),
}

pub struct Review {
    at: usize,
    check: Check,
    conflicts: Conflicts,
    /// Changes sent so far, and of how many, once under way.
    sending: Option<(usize, usize)>,
    /// Quit when everything is sent.
    leave: bool,
}

enum Check {
    Waiting,
    Done,
    Failed(String),
}

/// Work for a background thread.
pub enum Job {
    Check(Changes),
    Send(Changes),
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

/// Types a key into a text field.
fn type_into(input: &mut Input, key: KeyEvent) {
    let control = key.modifiers.contains(KeyModifiers::CONTROL);
    let request = match key.code {
        KeyCode::Char('w') if control => InputRequest::DeletePrevWord,
        KeyCode::Char('u') if control => InputRequest::DeleteLine,
        KeyCode::Char('a') if control => InputRequest::GoToStart,
        KeyCode::Char('e') if control => InputRequest::GoToEnd,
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

impl View {
    /// Ends the program, unless unsent changes need a decision first.
    pub fn quit(&mut self) -> bool {
        if self.draft.changes.is_empty() {
            return false;
        }
        self.mode = Mode::Quit;
        true
    }

    /// Keys for whatever is open over the dashboard; false ends the program.
    pub fn press_mode(&mut self, key: KeyEvent) -> bool {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        let stop = control && key.code == KeyCode::Char('c');
        match &mut self.mode {
            Mode::Normal => {}
            Mode::Quit => match key.code {
                KeyCode::Char('d') => return false,
                _ if stop => return false,
                KeyCode::Char('w') => self.review(true),
                KeyCode::Esc => self.mode = Mode::Normal,
                _ => {}
            },
            Mode::Command(input) => match key.code {
                KeyCode::Esc => self.mode = Mode::Normal,
                _ if stop => self.mode = Mode::Normal,
                KeyCode::Backspace if input.value().is_empty() => self.mode = Mode::Normal,
                KeyCode::Enter => {
                    let command = input.value().trim().to_string();
                    self.mode = Mode::Normal;
                    return self.command(&command);
                }
                _ => type_into(input, key),
            },
            Mode::Review(_) => self.press_review(key, stop),
            Mode::Reverts(entries, at) => match key.code {
                KeyCode::Char('j') | KeyCode::Down => *at = (*at + 1).min(entries.len() - 1),
                KeyCode::Char('k') | KeyCode::Up => *at = at.saturating_sub(1),
                KeyCode::Enter => {
                    let entry = entries.swap_remove(*at);
                    self.mode = Mode::Normal;
                    self.revert(entry);
                }
                KeyCode::Esc | KeyCode::Char('q') => self.mode = Mode::Normal,
                _ if stop => self.mode = Mode::Normal,
                _ => {}
            },
        }
        true
    }

    fn command(&mut self, command: &str) -> bool {
        match command {
            "" => {}
            "w" => self.review(false),
            "wq" | "x" if self.draft.changes.is_empty() => return false,
            "wq" | "x" => self.review(true),
            "q" => return self.quit(),
            "q!" => return false,
            "revert" => match journal::path().map(|path| journal::read(&path)) {
                Some(Ok(entries)) if !entries.is_empty() => {
                    self.mode = Mode::Reverts(entries.into_iter().rev().collect(), 0);
                }
                Some(Err(err)) => self.notice = Some(format!("Couldn't read the journal: {err}")),
                _ => self.notice = Some("Nothing sent yet".into()),
            },
            _ => self.notice = Some(format!("Not a command: {command}")),
        }
        true
    }

    /// Opens the review and checks in the background what changed on the website.
    pub fn review(&mut self, leave: bool) {
        if self.draft.changes.is_empty() {
            self.notice = Some("Nothing to send".into());
            return;
        }
        self.mode = Mode::Review(Review {
            at: 0,
            check: Check::Waiting,
            conflicts: Conflicts::new(),
            sending: None,
            leave,
        });
        self.job = Some(Job::Check(self.draft.changes.clone()));
    }

    fn press_review(&mut self, key: KeyEvent, stop: bool) {
        let Mode::Review(review) = &mut self.mode else {
            return;
        };
        if review.sending.is_some() {
            return;
        }
        let changes = &self.draft.changes;
        let rows = sheet::review(&self.base, &self.report, changes, &review.conflicts);
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => review.at = (review.at + 1).min(rows.len() - 1),
            KeyCode::Char('k') | KeyCode::Up => review.at = review.at.saturating_sub(1),
            KeyCode::Char(c @ ('o' | 't')) => {
                let key = rows.get(review.at).and_then(|r| r.0);
                let Some((key, theirs)) = key.and_then(|k| review.conflicts.remove_entry(&k))
                else {
                    return;
                };
                review.at = next_conflict(&rows, &review.conflicts).unwrap_or(0);
                // The server's version is what the rest of the draft builds on from here.
                self.base.events.retain(|e| e.key != key);
                self.base.events.extend(theirs.clone());
                self.draft.resolve(key, theirs, c == 'o');
                self.refresh = Refresh::Requested;
                self.redraft();
                if self.draft.changes.is_empty() {
                    self.mode = Mode::Normal;
                    self.notice = Some("Nothing left to send".into());
                }
            }
            KeyCode::Enter => match review.check {
                Check::Done if review.conflicts.is_empty() => {
                    review.sending = Some((0, changes.len()));
                    self.job = Some(Job::Send(changes.clone()));
                }
                Check::Failed(_) => {
                    let leave = review.leave;
                    self.review(leave);
                }
                _ => {}
            },
            KeyCode::Esc | KeyCode::Char('q') => self.mode = Mode::Normal,
            _ if stop => self.mode = Mode::Normal,
            _ => {}
        }
    }

    /// Takes in which of the draft's workouts changed on the website too.
    pub fn checked(&mut self, result: Result<Conflicts, String>) {
        let Mode::Review(review) = &mut self.mode else {
            return;
        };
        match result {
            Ok(conflicts) => {
                review.conflicts = conflicts;
                review.check = Check::Done;
                let changes = &self.draft.changes;
                let rows = sheet::review(&self.base, &self.report, changes, &review.conflicts);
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
        let leave = matches!(&self.mode, Mode::Review(review) if review.leave);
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
        let mut notice = match sent.outcome.error {
            None if leave && sent.journal.is_none() => return false,
            None => format!(
                "Sent {} · :revert undoes {}",
                count(total, "change"),
                if total == 1 { "it" } else { "them" }
            ),
            Some(err) => format!(
                "Sent {} of {total} · {err} · the rest is still in your draft · :w retries",
                done.len()
            ),
        };
        if let Some(err) = sent.journal {
            notice += &format!(" · couldn't write the journal, so :revert won't list this: {err}");
        }
        self.notice = Some(notice);
        true
    }

    /// Loads the reversal of an earlier send as a draft, which then goes through the same
    /// review and conflict check as any other.
    fn revert(&mut self, entry: Entry) {
        let mut after: Vec<PlanEvent> = Vec::new();
        let mut edits: Vec<Edit> = Vec::new();
        let mut days = Vec::new();
        for change in entry.changes {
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
            }
            self.notice = Some("Loaded as a draft · :w sends it · u drops it".into());
        }
    }

    /// The planned workouts an operation works on: the one under the cursor, or on the overview
    /// the whole week. Finished ones are only counted.
    fn targets(&self) -> (Vec<PlanKey>, usize) {
        let days = if self.focus == DAYS {
            self.day..self.day + 1
        } else {
            let monday = self.day / 7 * 7;
            monday..monday + 7
        };
        let mut plans: Vec<&Planned> = Vec::new();
        for day in &self.report.calendar[days] {
            let pair = day.pairs().get(self.pair).and_then(|p| p.1);
            let picked = |i: usize| self.focus != DAYS || pair == Some(i);
            plans.extend(
                (day.plans.iter().enumerate())
                    .filter(|&(i, p)| p.mark != Mark::Deleted && picked(i))
                    .map(|(_, p)| p),
            );
        }
        let (locked, open): (Vec<&Planned>, _) = plans.into_iter().partition(|p| p.locked);
        (open.iter().map(|p| p.key).collect(), locked.len())
    }

    pub fn delete(&mut self) {
        let (keys, locked) = self.targets();
        self.edit(keys.iter().map(|&key| (key, None)).collect());
        self.notice = match (keys.len(), locked) {
            (0, 0) => Some("No planned workout here".into()),
            (0, 1) if self.focus == DAYS => Some("Already run, so it's locked".into()),
            (_, 0) => None,
            (_, 1) => Some("1 already run, left as it is".into()),
            (_, n) => Some(format!("{n} already run, left as they are")),
        };
    }

    fn at(&self) -> At {
        At {
            date: self.report.date(self.day),
            pair: self.pair,
        }
    }

    /// One undo step. Returns whether the draft changed.
    fn edit(&mut self, edits: Vec<Edit>) -> bool {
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
        if let Some(day) = self.report.day_index(at.date) {
            (self.day, self.pair) = (day, at.pair);
        }
        self.redraft();
        self.reveal = Some(if self.focus == 0 {
            Reveal::Week
        } else {
            Reveal::Panel
        });
    }

    /// The footer's lines about the plan: the draft, then whatever is being asked or typed.
    /// Without the latter, `true` lets the usual keys follow.
    pub fn plan_footer(&self) -> (Vec<Line<'static>>, bool) {
        let changes = self.draft.changes.len();
        let bold = |text: String| Span::styled(text, Style::new().fg(ORANGE).bold());
        let mut lines = Vec::new();
        if changes > 0 && !matches!(self.mode, Mode::Quit) {
            lines.push(Line::from(vec![
                bold(" DRAFT ".into()),
                Span::raw(format!(
                    " {}{} · :w send · u undo",
                    count(changes, "change"),
                    self.effect()
                )),
            ]));
        }
        match &self.mode {
            Mode::Normal => match &self.notice {
                Some(notice) => lines.push(Line::from(bold(format!(" {notice}")))),
                None => return (lines, true),
            },
            Mode::Quit => lines.push(Line::from(vec![
                bold(format!(" {} ", count(changes, "unsent change"))),
                Span::raw(" w send · d discard · Esc stay"),
            ])),
            Mode::Command(input) => {
                let mut spans = vec![Span::raw(" :")];
                spans.extend(field(input));
                lines.push(Line::from(spans));
            }
            _ => lines.push(Line::raw("")),
        }
        (lines, false)
    }

    /// What the draft does to the week under the cursor.
    fn effect(&self) -> String {
        let week = self.day / 7;
        let (old, new) = (&self.base.weeks[week], &self.report.weeks[week]);
        let mut out = String::new();
        let (a, b) = (old.plan.load.round(), new.plan.load.round());
        if a != b {
            out += &format!(" · load {a:.0} → {b:.0}");
        }
        let form = |report: &Report| {
            let mut days = (7 * week..7 * week + 7).rev();
            days.find_map(|d| report.days[d].map(|c| (d, c.form().round())))
        };
        if let Some((day, b)) = form(&self.report) {
            let a = form(&self.base).map(|(_, a)| a);
            if a != Some(b) {
                let day = self.report.date(day).format("%a");
                let a = a.map_or("–".into(), signed);
                out += &format!(" · Form {day} {a} → {}", signed(b));
            }
        }
        out
    }

    /// Draws what is open over the dashboard.
    pub fn draw_mode(&self, buf: &mut Buffer, area: Rect) {
        match &self.mode {
            Mode::Review(review) => self.draw_review(review, buf, area),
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
                let keys = "Enter load as a draft · j/k move · Esc back";
                sheet::draw(buf, area, ("Take back", keys), &rows, *at, true);
            }
            _ => {}
        }
    }

    fn draw_review(&self, review: &Review, buf: &mut Buffer, area: Rect) {
        let changes = &self.draft.changes;
        let list = sheet::review(&self.base, &self.report, changes, &review.conflicts);
        let mut rows: Vec<Row> = list.into_iter().map(|r| r.1).collect();
        let keys = match (&review.check, review.sending) {
            (_, Some((done, total))) => {
                format!("Sending {} of {total}…", (done + 1).min(total))
            }
            (Check::Waiting, _) => "Checking what changed on Intervals.icu… · Esc back".into(),
            (Check::Failed(err), _) => {
                rows.push(Row::default());
                rows.push(sheet::warning(err, HARD));
                "Enter try again · Esc back".into()
            }
            _ if !review.conflicts.is_empty() => {
                rows.push(Row::default());
                rows.push(sheet::warning("Changed on Intervals.icu too", HARD));
                "o keep yours · t take theirs · j/k move · Esc back".into()
            }
            _ if review.leave => "Enter send and quit · j/k scroll · Esc back".into(),
            _ => "Enter send · j/k scroll · Esc back".into(),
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
