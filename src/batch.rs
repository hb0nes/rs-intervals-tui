//! Staged edits to a selection. One acceptance creates one dashboard history entry.
use crate::{
    days::clock,
    interactive::View,
    keys::{self, labels::*},
    planner::{Mode, Writing, letter},
    sheet::{self, Row},
    steps::{Editor, Linked, Pressed},
    ui::{self, ACCENT, EASY, MUTED, ORANGE, PLAN},
    workout::PlanEvent,
};
use ratatui::{
    buffer::Buffer,
    crossterm::event::KeyEvent,
    layout::Rect,
    style::Style,
    text::{Line, Span},
};

pub struct Batch {
    original: Vec<PlanEvent>,
    current: Vec<PlanEvent>,
    links: Vec<Option<Linked>>,
    locked: usize,
    at: usize,
    scroll: usize,
    pub editor: Option<Editor>,
    retry: Option<String>,
    message: Option<String>,
    confirm: bool,
}

impl Batch {
    fn changed(&self) -> usize {
        self.original
            .iter()
            .zip(&self.current)
            .filter(|(a, b)| !a.same(b))
            .count()
    }
    fn text(&self) -> String {
        self.current
            .iter()
            .enumerate()
            .map(|(i, e)| format!("### workout {}\n{}", i + 1, e.to_file()))
            .collect::<Vec<_>>()
            .join("\n")
    }
    fn writing(&self) -> Writing {
        let mut writing = Writing::new(self.current[0].clone(), None);
        writing.text = self.retry.clone().unwrap_or_else(|| self.text());
        writing
    }

    pub fn footer(&self) -> Line<'static> {
        if let Some(editor) = &self.editor {
            return editor.footer().into();
        }
        let hint = if self.confirm {
            format!("{BACK} again discards this batch · any other key returns")
        } else if let Some(msg) = &self.message {
            msg.clone()
        } else {
            format!(
                "{ROW_DOWN}/{ROW_UP} select · {BATCH_STEPS} steps · {TEXT} edit all · {RESET_ROW} reset row"
            )
        };
        Line::from(vec![
            ui::badge("BATCH", ui::FATIGUE),
            Span::raw(format!(" {hint}")),
        ])
    }

    pub fn draw(&self, view: &View, buf: &mut Buffer, area: Rect) {
        if let Some(editor) = &self.editor {
            return editor.draw(&view.base.zones, buf, area);
        }
        let total = |list: &[PlanEvent]| clock(list.iter().map(|e| e.metrics.secs).sum());
        let title = format!(
            "Edit selection · {} workouts · {} changed · {} → {}",
            self.current.len(),
            self.changed(),
            total(&self.original),
            total(&self.current)
        );
        let room = area.height.min(23).saturating_sub(2) as usize;
        let list = self.current.len().min((room / 2).max(1));
        let top = (self.at + 1).saturating_sub(list);
        let mut rows = vec![];
        for (i, (a, b)) in self
            .original
            .iter()
            .zip(&self.current)
            .enumerate()
            .skip(top)
            .take(list)
        {
            let changed = !a.same(b);
            let arrow = if i == self.at { "▶" } else { " " };
            let mark = if changed { "~" } else { " " };
            let duration = if a.metrics.secs == b.metrics.secs {
                clock(b.metrics.secs)
            } else {
                format!("{} → {}", clock(a.metrics.secs), clock(b.metrics.secs))
            };
            rows.push(
                Row::new(vec![
                    Span::styled(
                        format!("{arrow}{mark} {}  ", b.day().format("%a %d %b")),
                        if changed { EASY } else { PLAN },
                    ),
                    Span::styled(b.name.clone(), Style::new().bold()),
                ])
                .right(duration),
            );
        }
        let current = &self.current[self.at];
        rows.push(Row::default());
        let original = &self.original[self.at];
        if !original.same(current) {
            rows.push(Row::new(Line::styled(
                format!("Before · {} · {}", original.day(), original.name),
                MUTED,
            )));
        } else {
            rows.push(Row::new(Line::styled("Original workout", MUTED)));
        }
        let steps: Vec<_> = current
            .description
            .lines()
            .filter(|l| !l.trim().is_empty())
            .collect();
        let count = room.saturating_sub(rows.len() + 1);
        let offset = self.scroll.min(steps.len().saturating_sub(count));
        rows.push(Row::new(Line::styled(
            format!(
                "{} · {} · {} hard",
                current.name,
                clock(current.metrics.secs),
                clock(current.metrics.zones[2..].iter().sum())
            ),
            Style::new().fg(ACCENT).bold(),
        )));
        for line in steps.into_iter().skip(offset).take(count) {
            let tokens = line
                .split_inclusive(char::is_whitespace)
                .map(|w| {
                    let color = if w.trim().ends_with('x') {
                        ORANGE
                    } else if w.contains('%') {
                        EASY
                    } else if w.starts_with(|c: char| c.is_ascii_digit()) {
                        PLAN
                    } else {
                        MUTED
                    };
                    Span::styled(w.to_owned(), color)
                })
                .collect::<Vec<_>>();
            rows.push(Row::new(tokens));
        }
        rows.resize_with(room, Row::default);
        let keys = if self.retry.is_some() {
            format!("{TEXT} fix text · {BACK} drop invalid edit")
        } else {
            let skipped = if self.locked == 0 {
                String::new()
            } else {
                format!(" · {} locked", self.locked)
            };
            format!(
                "{OPEN} apply to draft · {BACK} cancel · {PREVIEW_UP}/{PREVIEW_DOWN} steps{skipped}"
            )
        };
        sheet::draw(buf, area, (&title, &keys), &rows, self.at - top, true);
    }
}

impl View {
    pub fn start_batch(&mut self, events: Vec<PlanEvent>, locked: usize, text: bool) {
        let links = events
            .iter()
            .map(|e| self.local.linked(e).cloned())
            .collect();
        let batch = Batch {
            original: events.clone(),
            current: events,
            links,
            locked,
            at: 0,
            scroll: 0,
            editor: None,
            retry: None,
            message: None,
            confirm: false,
        };
        if text {
            self.writing = Some(batch.writing());
        }
        self.mode = Mode::Batch(Box::new(batch));
    }

    pub fn batch_written(&mut self, result: Result<Option<String>, String>) {
        let Mode::Batch(batch) = &mut self.mode else {
            return;
        };
        let text = match result {
            Ok(Some(text)) => text,
            Ok(None) => return,
            Err(e) => {
                batch.message = Some(e);
                return;
            }
        };
        let parsed = crate::workout::read_batch(&text, batch.current.iter(), &self.base.zones);
        match parsed {
            Ok(events)
                if events
                    .iter()
                    .all(|e| self.report.day_index(e.day()).is_some()) =>
            {
                for (i, e) in events.iter().enumerate() {
                    if e.description != batch.current[i].description {
                        batch.links[i] = None;
                    }
                }
                batch.at = events
                    .iter()
                    .zip(&batch.current)
                    .position(|(a, b)| !a.same(b))
                    .unwrap_or(batch.at);
                batch.current = events;
                batch.retry = None;
                batch.message = None;
            }
            result => {
                batch.retry = Some(text);
                batch.message = Some(result.err().unwrap_or_else(|| crate::planner::PAST.into()));
            }
        }
    }

    pub fn press_batch(&mut self, key: KeyEvent) {
        let Mode::Batch(b) = &mut self.mode else {
            return;
        };
        if let Some(editor) = &mut b.editor {
            match editor.press(key, &self.base.zones) {
                Pressed::Keep => {
                    b.links[b.at] = editor.linked();
                    b.current[b.at] = b.editor.take().unwrap().event;
                }
                Pressed::Drop => b.editor = None,
                Pressed::Text => {
                    editor.set_notice(format!("{OPEN} keep row first, then {TEXT} edit all"));
                }
                Pressed::Stay => {}
            }
            return;
        }
        if key
            .modifiers
            .contains(ratatui::crossterm::event::KeyModifiers::CONTROL)
            && !STOP.matches(key)
        {
            return;
        }
        let code = if STOP.matches(key) {
            keys::BACK
        } else {
            letter(key.code)
        };
        if b.confirm && !matches!(code, keys::BACK | keys::CLOSE) {
            b.confirm = false;
            return;
        }
        if b.retry.is_some() && code != keys::TEXT {
            if code == keys::BACK {
                b.retry = None;
                b.message = None;
            }
            return;
        }
        if b.retry.is_none() {
            b.message = None;
        }
        let n = b.current.len();
        if !matches!(code, keys::PREVIEW_UP | keys::PREVIEW_DOWN) {
            b.scroll = 0;
        }
        match code {
            keys::PREVIEW_UP => b.scroll = b.scroll.saturating_sub(3),
            keys::PREVIEW_DOWN => {
                b.scroll = (b.scroll + 3).min(b.current[b.at].description.lines().count())
            }
            keys::ROW_DOWN => b.at = (b.at + 1) % n,
            keys::ROW_UP => b.at = (b.at + n - 1) % n,
            keys::RESET_ROW => {
                b.current[b.at] = b.original[b.at].clone();
                b.links[b.at] = self.local.linked(&b.original[b.at]).cloned();
            }
            keys::TEXT => self.writing = Some(b.writing()),
            keys::BATCH_STEPS => {
                let mut editor = Editor::new(
                    b.current[b.at].clone(),
                    crate::draft::At {
                        date: b.current[b.at].day(),
                        pair: 0,
                    },
                    false,
                );
                if let (Some(e), Some(link)) = (&mut editor, &b.links[b.at]) {
                    e.relink(link);
                }
                if editor.is_none() {
                    b.message = Some(format!("No steps · {TEXT} edit all"));
                }
                b.editor = editor;
            }
            keys::OPEN => {
                let Mode::Batch(b) = std::mem::take(&mut self.mode) else {
                    return;
                };
                let changed = b.changed();
                let mut edits = vec![];
                for ((old, event), link) in b.original.iter().zip(b.current).zip(b.links) {
                    self.local.remember(&event, link);
                    if !event.same(old) {
                        edits.push((event.key, Some(event)));
                    }
                }
                self.selection = None;
                if changed > 0 {
                    self.edit(edits);
                    self.notice = Some(format!("Updated {changed} of {n} · {UNDO} undo"));
                }
            }
            keys::BACK | keys::CLOSE => {
                if b.changed() > 0 && !b.confirm {
                    b.confirm = true;
                } else {
                    self.mode = Mode::Normal;
                }
            }
            _ => {}
        }
    }
}
