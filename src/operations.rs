//! Operations on several workouts at once, each in a sheet that previews on the dashboard:
//! scale, progress, swap and copy weeks.

use crate::keys;
use chrono::TimeDelta;
use ratatui::{
    buffer::Buffer,
    crossterm::event::KeyEvent,
    layout::Rect,
    style::Style,
    text::{Line, Span},
};
use uuid::Uuid;

use crate::keys::labels::*;
use crate::{
    adjust,
    data::Zones,
    days::clock,
    draft::{Edit, Mark},
    interactive::View,
    planner::{Mode, Repeat, copy, count, letter},
    sheet::{self, Row},
    ui::{MUTED, PLAN},
    workout::{PlanEvent, PlanKey},
};

/// What a sheet does to the workouts it lists.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Scale {
        percent: u32,
        /// Keep the number of reps and make them shorter or longer.
        shorter: bool,
    },
    Progress,
}

pub struct Proposal {
    kind: Kind,
    list: Vec<Item>,
    at: usize,
    /// What had to be left out, and the days it is about.
    skipped: Option<String>,
    span: (usize, usize),
}

struct Item {
    event: PlanEvent,
    /// How far up it goes when progressing.
    notches: i32,
    /// The other way to scale reps than the rest of the sheet.
    flip: bool,
    on: bool,
}

impl Proposal {
    pub fn day(&self) -> chrono::NaiveDate {
        self.list[self.at].event.day()
    }

    fn result(&self, item: &Item, zones: &Zones) -> Option<PlanEvent> {
        let now = match self.kind {
            Kind::Scale { percent, shorter } => {
                adjust::scale(&item.event, percent, shorter != item.flip, zones)
            }
            Kind::Progress => adjust::progress(&item.event, item.notches, zones),
        };
        Some(now).filter(|now| item.on && !now.same(&item.event))
    }

    fn edits(&self, zones: &Zones) -> Vec<Edit> {
        let results = self.list.iter().filter_map(|item| self.result(item, zones));
        results.map(|now| (now.key, Some(now))).collect()
    }

    fn title(&self) -> String {
        match self.kind {
            Kind::Scale { percent, shorter } => {
                let how = match (shorter, percent < 100) {
                    (true, true) => "shorter reps",
                    (true, false) => "longer reps",
                    (false, true) => "fewer reps",
                    (false, false) => "more reps",
                };
                format!("Scale to {percent}% · {how}")
            }
            Kind::Progress => "Progress".into(),
        }
    }

    fn keys(&self) -> String {
        match self.kind {
            Kind::Scale { .. } => {
                format!(
                    " {} 10% · {INCREASE}/{DECREASE} 5% · {FLIP} reps/time · {FLIP_ALL} all · {ROW_DOWN}/{ROW_UP} move · {INCLUDE} toggle",
                    crate::palette::Action::Scale.shortcuts()
                )
            }
            Kind::Progress => {
                format!(
                    " {INCREASE}/{DECREASE} adjust this workout · {ROW_DOWN}/{ROW_UP} move · {INCLUDE} toggle"
                )
            }
        }
    }
}

/// Picking the week to swap with or copy to.
pub struct OtherWeek {
    copy: bool,
    /// First and last week it is about.
    from: (usize, usize),
    pub at: usize,
}

impl View {
    /// Opens a sheet for the workout, selection or week under the cursor.
    pub fn propose(&mut self, kind: Kind) {
        if let Some(proposal) = self.proposal(kind) {
            self.selection = None;
            self.show_draft(proposal.edits(&self.base.zones));
            self.mode = Mode::Propose(proposal);
        }
    }

    fn proposal(&mut self, kind: Kind) -> Option<Proposal> {
        let (open, locked) = self.targets();
        let skipped = self.skipped(open.len(), locked.len());
        if open.is_empty() {
            self.notice = skipped;
            return None;
        }
        let events = open.iter().filter_map(|&key| self.planned(key));
        let list = events
            .map(|event| Item {
                notches: i32::from(!adjust::is_recovery(&event)),
                flip: false,
                on: true,
                event,
            })
            .collect();
        Some(Proposal {
            kind,
            list,
            at: 0,
            skipped,
            span: self.span(),
        })
    }

    /// Does the same again here, without asking.
    pub fn propose_again(&mut self, kind: Kind) {
        if let Some(proposal) = self.proposal(kind) {
            self.selection = None;
            self.apply(&proposal);
        }
    }

    fn apply(&mut self, proposal: &Proposal) {
        let edits = proposal.edits(&self.base.zones);
        let done = match proposal.kind {
            Kind::Scale { percent, .. } => format!("to {percent}%"),
            Kind::Progress => "one step up".into(),
        };
        self.notice = Some(match edits.len() {
            0 => "No change".into(),
            n => format!("{} {done} · {UNDO} undoes it", count(n, "workout")),
        });
        self.edit(edits);
        self.redraft();
        self.last = Some(Repeat::Propose(proposal.kind));
    }

    pub fn press_proposal(&mut self, key: KeyEvent) {
        let Mode::Propose(proposal) = &mut self.mode else {
            return;
        };
        let stop = STOP.matches(key);
        let code = letter(key.code);
        if stop || matches!(code, keys::BACK | keys::CLOSE) {
            self.mode = Mode::Normal;
            self.redraft();
            return;
        }
        if code == keys::OPEN {
            if let Mode::Propose(proposal) = std::mem::take(&mut self.mode) {
                self.apply(&proposal);
            }
            return;
        }
        let last = proposal.list.len() - 1;
        let item = &mut proposal.list[proposal.at];
        match (code, &mut proposal.kind) {
            (keys::ROW_DOWN, _) => proposal.at = (proposal.at + 1).min(last),
            (keys::ROW_UP, _) => proposal.at = proposal.at.saturating_sub(1),
            (keys::INCLUDE, _) => item.on = !item.on,
            (keys::FLIP, Kind::Scale { .. }) => item.flip = !item.flip,
            (keys::FLIP_ALL, Kind::Scale { shorter, .. }) => {
                *shorter = !*shorter;
                proposal.list.iter_mut().for_each(|item| item.flip = false);
            }
            (code, Kind::Scale { percent, .. }) => {
                let by = match code {
                    keys::INCREASE | keys::PLUS_ALT => 5,
                    keys::DECREASE | keys::MINUS_ALT => -5,
                    _ => match crate::palette::Action::scale_delta(code) {
                        Some(by) => by,
                        None => return,
                    },
                };
                *percent = percent.saturating_add_signed(by.into()).clamp(30, 200);
            }
            (
                keys::INCREASE | keys::PLUS_ALT | keys::DECREASE | keys::MINUS_ALT,
                Kind::Progress,
            ) => {
                item.notches += if matches!(code, keys::INCREASE | keys::PLUS_ALT) {
                    1
                } else {
                    -1
                };
                item.on = true;
            }
            _ => return,
        }
        let edits = proposal.edits(&self.base.zones);
        self.show_draft(edits);
    }

    pub fn draw_proposal(&self, proposal: &Proposal, buf: &mut Buffer, area: Rect) {
        let zones = &self.base.zones;
        let mut rows: Vec<Row> = proposal
            .list
            .iter()
            .map(|item| proposed(item, proposal.result(item, zones).as_ref()))
            .collect();
        rows.push(Row::default());
        let before = self.base.drafted(&self.draft.changes);
        let (first, last) = proposal.span;
        let weeks = first / 7..=last / 7;
        rows.extend(sheet::effects(&before, &self.report, |w| {
            weeks.contains(&w)
        }));
        if let Some(skipped) = &proposal.skipped {
            rows.push(Row::new(Line::styled(skipped.clone(), MUTED)));
        }
        let keys = format!("{OPEN} apply · {BACK} drop");
        sheet::draw(
            buf,
            area,
            (&proposal.title(), &keys),
            &rows,
            proposal.at,
            true,
        );
    }

    /// Asks which week to swap with or copy to.
    pub fn pick_week(&mut self, copy: bool) {
        if self.marked().is_some() {
            self.notice = Some("Clear marked days before copying or swapping whole weeks".into());
            return;
        }
        let week = self.day / 7;
        let from = if copy && self.selection.is_some() {
            let (first, last) = self.span();
            (first / 7, last / 7)
        } else {
            (week, week)
        };
        self.selection = None;
        if self.weeks_plans(from).is_empty() {
            self.notice = Some("No planned workout here".into());
            return;
        }
        let weeks = self.report.weeks.len();
        let at = if from.1 + 1 < weeks {
            from.1 + 1
        } else {
            from.0.saturating_sub(1)
        };
        self.mode = Mode::Week(OtherWeek { copy, from, at });
        self.preview_week();
    }

    /// Workouts of some weeks with whether they have been run.
    fn weeks_plans(&self, (first, last): (usize, usize)) -> Vec<(PlanEvent, bool)> {
        let days = &self.report.calendar[7 * first..7 * last + 7];
        let plans = days.iter().flat_map(|d| &d.plans);
        let plans = plans.filter(|p| p.mark != Mark::Deleted);
        plans
            .filter_map(|p| Some((self.planned(p.key)?, p.locked)))
            .collect()
    }

    /// What picking `at` does: every edit, and how many workouts it leaves where they are.
    fn week_edits(&self, pick: &OtherWeek) -> (Vec<Edit>, usize) {
        let days = 7 * (pick.at as i64 - pick.from.0 as i64);
        let moved = |event: PlanEvent, days: i64| PlanEvent {
            start: event.start + TimeDelta::days(days),
            ..event
        };
        let here = self.weeks_plans(pick.from);
        if pick.copy {
            let made = here.into_iter().map(|(event, _)| {
                let key = PlanKey::New(Uuid::new_v4());
                (key, Some(moved(copy(&event, key), days)))
            });
            return (made.collect(), 0);
        }
        let there = self.weeks_plans((pick.at, pick.at));
        let both = here.into_iter().map(|p| (p, days));
        let both: Vec<_> = both.chain(there.into_iter().map(|p| (p, -days))).collect();
        let locked = both.iter().filter(|((_, locked), _)| *locked).count();
        let open = both.into_iter().filter(|((_, locked), _)| !locked);
        let edits = open.map(|((event, _), days)| (event.key, Some(moved(event, days))));
        (edits.collect(), locked)
    }

    fn preview_week(&mut self) {
        self.redraft();
        if let Mode::Week(pick) = &self.mode {
            let edits = self.week_edits(pick).0;
            if self.fits(&edits) {
                self.show_draft(edits);
            }
        }
    }

    pub fn press_week(&mut self, key: KeyEvent) {
        let Mode::Week(pick) = &mut self.mode else {
            return;
        };
        let stop = STOP.matches(key);
        let last = self.report.weeks.len() - 1;
        match letter(key.code) {
            keys::ROW_DOWN => pick.at = (pick.at + 1).min(last),
            keys::ROW_UP => pick.at = pick.at.saturating_sub(1),
            keys::OPEN => {
                self.redraft();
                if let Mode::Week(pick) = std::mem::take(&mut self.mode) {
                    self.take_week(&pick);
                }
                return;
            }
            _ if stop || matches!(key.code, keys::BACK | keys::CLOSE) => {
                self.mode = Mode::Normal;
                self.redraft();
                return;
            }
            _ => return,
        }
        self.preview_week();
    }

    fn take_week(&mut self, pick: &OtherWeek) {
        let (edits, locked) = self.week_edits(pick);
        if pick.copy && self.fits(&edits) {
            for ((src, _), (key, _)) in self.weeks_plans(pick.from).iter().zip(&edits) {
                self.local.copy_link(src, *key);
            }
        }
        let n = edits.len();
        let week = self.report.weeks[pick.at].start.format("%m-%d");
        self.notice = Some(if !self.fits(&edits) {
            crate::planner::PAST.into()
        } else if !self.edit(edits) {
            "No change".into()
        } else if pick.copy {
            format!("Copied {} to the week of {week}", count(n, "workout"))
        } else {
            let left = match self.skipped(n, locked) {
                Some(left) => format!(" · {left}"),
                None => String::new(),
            };
            format!("Swapped with the week of {week}{left}")
        });
    }

    pub fn draw_weeks(&self, pick: &OtherWeek, buf: &mut Buffer, area: Rect) {
        let before = self.base.drafted(&self.draft.changes);
        let here = self.report.weeks[pick.from.0].start.format("%m-%d");
        let title = match (pick.copy, pick.from.1 - pick.from.0) {
            (true, 0) => format!("Copy the week of {here} to"),
            (true, n) => format!("Copy {} from {here} on to", count(n + 1, "week")),
            (false, _) => format!("Swap the week of {here} with"),
        };
        let rows: Vec<Row> = (before.weeks.iter().zip(&self.report.weeks))
            .enumerate()
            .map(|(i, (old, new))| {
                let same = (pick.from.0..=pick.from.1).contains(&i);
                let day = new.start.format("%m-%d").to_string();
                let style = if same {
                    Style::new().fg(MUTED)
                } else {
                    Style::new()
                };
                let (a, b) = (old.plan.show_load(), new.plan.show_load());
                let load = if a == b { a } else { format!("{a} → {b}") };
                let note = if same { "  selected" } else { "" };
                Row::new(vec![
                    Span::styled(format!("{day}  "), style),
                    Span::styled(clock(new.plan.hours * 3_600.0), PLAN),
                    Span::styled(note, MUTED),
                ])
                .right(format!("load {load}"))
            })
            .collect();
        let keys = week_keys();
        sheet::draw(buf, area, (&title, &keys), &rows, pick.at, true);
    }
}

fn week_keys() -> String {
    format!("{ROW_DOWN}/{ROW_UP} week · {OPEN} apply · {BACK} drop")
}
/// The keys of a sheet, for the footer.
pub fn footer(mode: &Mode) -> String {
    match mode {
        Mode::Propose(proposal) => proposal.keys(),
        _ => format!(" {}", week_keys()),
    }
}

/// `old → new` with time and load, or why it stays.
fn proposed(item: &Item, now: Option<&PlanEvent>) -> Row {
    let (old, day) = (&item.event, item.event.start.format("%a %m-%d"));
    let load = |e: &PlanEvent| e.metrics.load.map_or("L?".into(), |l| format!("L{l:.0}"));
    let Some(now) = now else {
        let why = if item.on { "no change" } else { "left out" };
        let text = format!("{day}  {}", old.name);
        return Row::new(Line::styled(text, MUTED)).right(Line::styled(why, MUTED));
    };
    let name = if old.name == now.name {
        old.name.clone()
    } else {
        format!("{} → {}", old.name, now.name)
    };
    let (a, b) = (clock(old.metrics.secs), clock(now.metrics.secs));
    Row::new(format!("{day}  {name}")).right(format!("{a} → {b} · {} → {}", load(old), load(now)))
}
