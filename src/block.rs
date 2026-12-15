//! Build consecutive future weeks from one base week. The report previews the draft.
use crate::{
    adjust,
    data::Zones,
    draft::{Edit, Mark},
    interactive::View,
    keys::{self, labels::*},
    planner::{Mode, copy, count, letter},
    sheet::{self, Row},
    ui::{ACTUAL, EASY, MUTED, ORANGE, PLAN},
    workout::{PlanEvent, PlanKey},
};
use chrono::TimeDelta;
use ratatui::{
    buffer::Buffer,
    crossterm::event::KeyEvent,
    layout::Rect,
    text::{Line, Span},
};
use uuid::Uuid;

const SETTINGS: usize = 7;

pub struct Builder {
    source: usize,
    events: Vec<PlanEvent>,
    first: usize,
    length: usize,
    percent: bool,
    growth: u32,
    easy: u32,
    reps: u32,
    every: usize,
    deload: u32,
    at: usize,
    excluded: Vec<bool>,
    occupied: Vec<bool>,
    preview: Vec<Vec<PlanEvent>>,
    review: bool,
    row: usize,
}

impl Builder {
    fn stage(&self, i: usize) -> (u32, bool) {
        let n = self.excluded[self.first..=self.first + i]
            .iter()
            .filter(|v| !**v)
            .count();
        if self.every == 0 || n == 0 {
            return (n as u32, false);
        }
        ((n - n / self.every) as u32, n.is_multiple_of(self.every))
    }

    fn generate(&self, i: usize, zones: &Zones) -> Vec<PlanEvent> {
        let (level, deload) = self.stage(i);
        let days = 7 * (self.first + i - self.source) as i64;
        self.events
            .iter()
            .map(|base| {
                let mut next = if self.percent {
                    adjust::scale(base, 100 + level * self.growth, false, zones)
                } else {
                    adjust::build(base, level * self.easy, level * self.reps, zones)
                };
                if deload {
                    next = adjust::scale(&next, self.deload, false, zones);
                }
                next.start += TimeDelta::days(days);
                copy(&next, PlanKey::New(Uuid::new_v4()))
            })
            .collect()
    }
    fn edits(&self) -> Vec<Edit> {
        self.preview
            .iter()
            .enumerate()
            .filter(|(i, _)| !self.excluded[self.first + i])
            .flat_map(|(_, events)| events.iter().map(|e| (e.key, Some(e.clone()))))
            .collect()
    }
    fn shift(&mut self, by: i32, earliest: usize) {
        let change = |n: usize, low, high| n.saturating_add_signed(by as isize).clamp(low, high);
        let end = self.excluded.len();
        match self.at {
            0 => {
                self.first = change(self.first, earliest, end - 1);
                self.length = self.length.min(end - self.first);
            }
            1 => self.length = change(self.length, 1, end - self.first),
            2 => self.percent = !self.percent,
            3 if self.percent => self.growth = change(self.growth as usize, 0, 20) as u32,
            3 => self.easy = change(self.easy as usize, 0, 15) as u32,
            4 if !self.percent => self.reps = change(self.reps as usize, 0, 4) as u32,
            5 => {
                self.every = match (self.every, by) {
                    (0, 1) => 2,
                    (2, -1) => 0,
                    (0, _) => 0,
                    (n, _) => change(n, 2, 12),
                }
            }
            6 => self.deload = 5 * change((self.deload / 5) as usize, 6, 20) as u32,
            _ => {}
        }
    }
    pub fn footer(&self) -> String {
        if self.review {
            return format!(
                " {LEFT}/{RIGHT} week · {ROW_DOWN}/{ROW_UP} run · {OPEN} add to draft · {BACK} settings"
            );
        }
        format!(
            " {ROW_DOWN}/{ROW_UP} field · {LEFT}/{RIGHT} adjust · {INCLUDE} toggle week · {OPEN} review"
        )
    }
    fn included(&self) -> usize {
        self.excluded[self.first..self.first + self.length]
            .iter()
            .filter(|skip| !**skip)
            .count()
    }
    pub fn target(&self) -> usize {
        self.first + self.week()
    }
    fn week(&self) -> usize {
        if self.at < SETTINGS {
            return (0..self.length)
                .find(|&i| !self.excluded[self.first + i])
                .unwrap_or(0);
        }
        self.at - SETTINGS
    }

    pub fn draw(&self, v: &View, buf: &mut Buffer, area: Rect) {
        let date = |w: usize| v.report.weeks[w].start.format("%d %b").to_string();
        let mut rows = vec![];
        let title = if self.review {
            format!(
                "Review block · {} · {}",
                count(self.included(), "week"),
                count(self.included() * self.events.len(), "workout")
            )
        } else {
            let growth = if self.percent {
                format!("+{}% of base", self.growth)
            } else {
                format!("+{}m per easy run", self.easy)
            };
            for (name, value) in [
                ("First Monday", date(self.first)),
                ("Weeks", self.length.to_string()),
                (
                    "Progression",
                    if self.percent {
                        "Percentage"
                    } else {
                        "Minutes + reps"
                    }
                    .into(),
                ),
                ("Each build week", growth),
                (
                    "Interval reps",
                    if self.percent {
                        "Follow scale rules".into()
                    } else {
                        format!("+{} per set", self.reps)
                    },
                ),
                (
                    "Deload every",
                    if self.every == 0 {
                        "Off".into()
                    } else {
                        count(self.every, "week")
                    },
                ),
                ("Deload volume", format!("{}% of last build", self.deload)),
            ] {
                rows.push(Row::new(Line::styled(name, PLAN)).right(value));
            }
            format!(
                "Build from {} · {}",
                date(self.source),
                count(self.events.len(), "workout")
            )
        };
        let idx = self.week();
        for i in 0..self.length {
            if self.review && i != idx {
                continue;
            }
            let w = self.first + i;
            let (level, light) = self.stage(i);
            let mark = if self.excluded[w] { "○" } else { "✓" };
            let kind = if self.excluded[w] {
                String::new()
            } else if light {
                "Deload".into()
            } else {
                format!("Build {level}")
            };
            let totals = &v.report.weeks[w].plan;
            let desc = if self.excluded[w] {
                "skipped".into()
            } else {
                format!(
                    "{} · {:.1} km · L{} · {:.0}m hard",
                    crate::days::clock(totals.hours * 3600.),
                    totals.km,
                    totals.show_load(),
                    totals.hard
                )
            };
            let mut left = vec![Span::styled(
                format!("{mark} {}  {kind}", date(w)),
                if self.excluded[w] {
                    MUTED
                } else if light {
                    ACTUAL
                } else {
                    EASY
                },
            )];
            if self.occupied[w] {
                left.push(Span::styled(" +existing", ORANGE));
            }
            rows.push(Row::new(left).right(desc));
        }
        if self.review {
            rows.push(Row::new(Line::styled(
                format!("{} · proposed workouts", date(self.first + idx)),
                PLAN,
            )));
            for (base, e) in self.events.iter().zip(&self.preview[idx]) {
                let a = crate::days::clock(base.metrics.secs);
                let b = crate::days::clock(e.metrics.secs);
                let time = if a == b { a } else { format!("{a} → {b}") };
                rows.push(Row::new(format!("{}  {}", e.start.format("%a"), e.name)).right(time));
            }
        }
        let hint = if self.included() == 0 {
            "No weeks selected · Space includes a week"
        } else if self.review {
            "Existing workouts stay · one undo step"
        } else {
            "Skipped weeks do not advance the block · Esc cancel"
        };
        let at = if self.review { self.row + 2 } else { self.at };
        sheet::draw(buf, area, (&title, hint), &rows, at, true);
    }
}

impl View {
    pub fn build_block(&mut self) {
        let source = self.day / 7;
        let first = (source + 1).max(self.report.current.unwrap_or(source) + 1);
        let end = self.report.weeks.len();
        if first >= end {
            self.notice =
                Some("No future week in view · load more weeks or choose an earlier base".into());
            return;
        }
        let events: Vec<_> = self.report.calendar[source * 7..source * 7 + 7]
            .iter()
            .flat_map(|d| d.plans.iter())
            .filter(|p| p.mark != Mark::Deleted)
            .filter_map(|p| self.planned(p.key))
            .collect();
        if events.is_empty() {
            self.notice = Some("Choose a week with planned workouts".into());
            return;
        }
        let occupied: Vec<_> = self.report.weeks.iter().map(|w| w.plan.count > 0).collect();
        let builder = Builder {
            source,
            first,
            length: (end - first).min(4),
            events,
            percent: true,
            growth: 5,
            easy: 5,
            reps: 0,
            every: 4,
            deload: 70,
            at: 0,
            excluded: occupied.clone(),
            occupied,
            preview: vec![],
            review: false,
            row: 0,
        };
        self.mode = Mode::Build(Box::new(builder));
        self.preview_block();
    }

    fn preview_block(&mut self) {
        let Mode::Build(b) = &mut self.mode else {
            return;
        };
        b.preview = (0..b.length)
            .map(|i| b.generate(i, &self.base.zones))
            .collect();
        let edits = b.edits();
        self.show_draft(edits);
    }
    pub fn press_block(&mut self, key: KeyEvent) {
        let Mode::Build(b) = &mut self.mode else {
            return;
        };
        let code = letter(key.code);
        if matches!(code, keys::BACK | keys::CLOSE) || STOP.matches(key) {
            if b.review {
                b.review = false;
            } else {
                self.mode = Mode::Normal;
                self.redraft();
            }
            return;
        }
        if OPEN.matches(key) {
            if b.included() == 0 {
                return;
            }
            if !b.review {
                b.review = true;
                b.at = SETTINGS + (0..b.length).find(|&i| !b.excluded[b.first + i]).unwrap();
                return;
            }
            let edits = b.edits();
            let n = b.included();
            let first = edits[0].0;
            for (i, events) in b.preview.iter().enumerate() {
                if !b.excluded[b.first + i] {
                    for (src, event) in b.events.iter().zip(events) {
                        if src.same_workout(event) {
                            self.local.copy_link(src, event.key);
                        }
                    }
                }
            }
            self.mode = Mode::Normal;
            self.selection = None;
            self.edit(edits);
            self.seek(first);
            self.notice = Some(format!("Added {} · {UNDO} undo", count(n, "week")));
            return;
        }
        if matches!(
            code,
            keys::ROW_UP | keys::ROW_DOWN | keys::LEFT | keys::RIGHT
        ) {
            let next = matches!(code, keys::ROW_DOWN | keys::RIGHT);
            if b.review {
                let step = if next { 1 } else { b.length - 1 };
                if matches!(code, keys::ROW_UP | keys::ROW_DOWN) {
                    let n = b.events.len();
                    b.row = (b.row + if next { 1 } else { n - 1 }) % n;
                } else {
                    loop {
                        b.at = SETTINGS + (b.week() + step) % b.length;
                        if !b.excluded[b.target()] {
                            break;
                        }
                    }
                }
            } else if matches!(code, keys::ROW_UP | keys::ROW_DOWN) {
                let n = SETTINGS + b.length;
                let step = if next { 1 } else { n - 1 };
                loop {
                    b.at = (b.at + step) % n;
                    if !(b.at == 4 && b.percent || b.at == 6 && b.every == 0) {
                        break;
                    }
                }
            } else if b.at < SETTINGS {
                let earliest = b.source.max(self.report.current.unwrap_or(b.source)) + 1;
                b.shift(if next { 1 } else { -1 }, earliest);
                self.preview_block();
            }
        } else if !b.review && INCLUDE.matches(key) && b.at >= SETTINGS {
            let w = b.target();
            b.excluded[w] = !b.excluded[w];
            self.preview_block();
        }
    }
}
