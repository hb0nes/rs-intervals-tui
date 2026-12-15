//! Calendar edits share a review and apply as one undoable draft change.
use crate::{
    edit::Review,
    interactive::View,
    keys::labels::*,
    planner::Mode,
    steps::{Editor, Linked, Pressed},
    ui,
    workout::PlanEvent,
};
use ratatui::{
    buffer::Buffer,
    crossterm::event::KeyEvent,
    layout::Rect,
    text::{Line, Span},
};

pub struct Batch {
    review: Review,
    back: Option<Mode>,
    links: Vec<Option<Linked>>,
    pub editor: Option<Editor>,
}

impl Batch {
    pub fn adjust(&mut self, change: crate::adjust::Adjustment, zones: &crate::data::Zones) {
        self.review.adjust(change, zones);
        self.drop_stale_links();
    }
    fn drop_stale_links(&mut self) {
        for (i, event) in self.review.current.iter().enumerate() {
            if event.description != self.review.original(i).description {
                self.links[i] = None;
            }
        }
    }

    pub fn preview(&self) -> (chrono::NaiveDate, Vec<crate::draft::Edit>) {
        let at = self.review.at;
        let mut day = self.review.current[at].day();
        let edits = self
            .review
            .current
            .iter()
            .enumerate()
            .filter_map(|(i, event)| {
                let event = if i == at {
                    let active = self.editor.as_ref().map_or(event, |editor| &editor.event);
                    day = active.day();
                    active
                } else {
                    event
                };
                (self.review.included(i) && !event.same(self.review.original(i)))
                    .then(|| (event.key, Some(event.clone())))
            })
            .collect();
        (day, edits)
    }

    pub fn footer(&self) -> Line<'static> {
        if let Some(editor) = &self.editor {
            return editor.footer().into();
        }
        Line::from(vec![
            ui::badge("CALENDAR", ui::EASY),
            Span::raw(format!(" {}", self.review.footer())),
        ])
    }

    pub fn draw(&self, view: &View, buf: &mut Buffer, area: Rect) {
        if let Some(editor) = &self.editor {
            return editor.draw(&view.base.zones, buf, area);
        }
        self.review.draw(buf, area);
    }
}

impl View {
    pub fn offer_calendar_updates(&mut self, records: &[crate::library::history::Record]) {
        let Some(today) = self.report.today_index else {
            return;
        };
        let mut originals = vec![];
        let mut proposed = vec![];
        for day in self.report.calendar.iter().skip(today + 1) {
            for plan in day
                .plans
                .iter()
                .filter(|p| !p.locked && p.mark != crate::draft::Mark::Deleted)
            {
                let Some(event) = self.planned(plan.key) else {
                    continue;
                };
                let Some(id) = self.local.template(&event) else {
                    continue;
                };
                let Some((_, Some(after))) = records.iter().find(|(old, _)| {
                    old.event.key == crate::workout::PlanKey::Sent(id)
                        && old.event.name == event.name
                        && old.event.description.trim_end() == event.description.trim_end()
                }) else {
                    continue;
                };
                let mut next = if event.description == after.description {
                    event.clone()
                } else {
                    event.with_text(after.description.clone(), &self.base.zones)
                };
                next.name = after.name.clone();
                if !next.same(&event) {
                    originals.push(event);
                    proposed.push(next);
                }
            }
        }
        if originals.is_empty() {
            return;
        }
        let back = std::mem::take(&mut self.mode);
        self.start_batch(originals, 0, false);
        if let Mode::Batch(batch) = &mut self.mode {
            batch.back = Some(back);
            batch.review.selected = Some(vec![false; proposed.len()]);
            batch.review.current = proposed;
            batch.drop_stale_links();
        }
    }

    pub fn start_batch(&mut self, events: Vec<PlanEvent>, locked: usize, text: bool) {
        let links = events
            .iter()
            .map(|e| self.local.linked(e).cloned())
            .collect();
        let review = Review::calendar(events, locked);
        if text {
            self.writing = Some(review.writing());
        }
        self.mode = Mode::Batch(Box::new(Batch {
            review,
            back: None,
            links,
            editor: None,
        }));
    }

    pub fn batch_written(&mut self, result: Result<Option<String>, String>) {
        let Mode::Batch(b) = &mut self.mode else {
            return;
        };
        let before: Vec<_> = b
            .review
            .current
            .iter()
            .map(|e| e.description.clone())
            .collect();
        if b.review.written(result, &self.report) {
            self.mode = Mode::Normal;
            return;
        }
        for (i, event) in b.review.current.iter().enumerate() {
            if event.description != before[i] {
                b.links[i] = self.local.linked(event).cloned();
            }
        }
    }

    pub fn press_batch(&mut self, key: KeyEvent) {
        let Mode::Batch(b) = &mut self.mode else {
            return;
        };
        let at = b.review.at;
        if let Some(editor) = &mut b.editor {
            match editor.press(key, &self.base.zones) {
                Pressed::Keep => {
                    b.links[at] = editor.linked();
                    b.review.replace_row(b.editor.take().unwrap().event);
                }
                Pressed::Drop => b.editor = None,
                Pressed::Text => {
                    editor.set_notice(format!("{OPEN} keep row first, then {LIB_EDIT} edit all"));
                }
                Pressed::Stay => {}
            }
            return;
        }
        if b.back.is_none() && b.review.command_key(key, &self.base.zones) {
            if b.review.command.is_none() {
                b.drop_stale_links();
            }
            return;
        }
        if BACK.matches(key) || CLOSE.matches(key) || STOP.matches(key) {
            self.mode = b.back.take().unwrap_or_default();
        } else if b.back.is_none() && (LIB_EDIT.matches(key) || LIB_BULK.matches(key)) {
            self.writing = Some(b.review.writing());
        } else if b.review.navigate(key) {
            if RESET_ROW.matches(key) && b.review.current[at].same(b.review.original(at)) {
                b.links[at] = self.local.linked(b.review.original(at)).cloned();
            }
        } else if b.back.is_none() && BATCH_STEPS.matches(key) {
            let event = &b.review.current[at];
            let mut editor = Editor::new(
                event.clone(),
                crate::draft::At {
                    date: event.day(),
                    pair: 0,
                },
                false,
            );
            if let (Some(e), Some(link)) = (&mut editor, &b.links[at]) {
                e.relink(link);
            }
            if editor.is_none() {
                b.review.problem = Some(format!("No steps · {LIB_EDIT} edit all"));
            }
            b.editor = editor;
        } else if OPEN.matches(key) {
            let Mode::Batch(b) = std::mem::take(&mut self.mode) else {
                return;
            };
            let n = b.review.current.len();
            let mut edits = vec![];
            for (i, (event, link)) in b.review.current.iter().zip(b.links).enumerate() {
                if !b.review.included(i) {
                    continue;
                }
                self.local.remember(event, link);
                if !event.same(b.review.original(i)) {
                    edits.push((event.key, Some(event.clone())));
                }
            }
            self.selection = None;
            let changed = edits.len();
            self.edit(edits);
            if n == 1 {
                self.seek(b.review.current[0].key);
            }
            self.notice = Some(format!("Updated {changed} of {n} · {UNDO} undo"));
        }
    }
}
