//! Panels over the dashboard: the frame they share, and the review before sending.

use chrono::{Datelike, Days, NaiveDate};
use std::collections::{BTreeMap, BTreeSet};

use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Clear, Paragraph, Widget},
};

use crate::{
    data::{Report, Totals},
    days::clock,
    draft::{Change, Changes, Mark},
    ui::{ACCENT, EASY, HARD, MUTED, ORANGE, PLAN, TINT, signed},
    workout::{PlanEvent, PlanKey},
};

/// One line of a sheet, with a part held to the right edge.
#[derive(Default)]
pub struct Row {
    pub week: Option<NaiveDate>,
    pub left: Line<'static>,
    pub right: Line<'static>,
}

impl Row {
    pub fn new(left: impl Into<Line<'static>>) -> Self {
        Self {
            left: left.into(),
            ..Self::default()
        }
    }

    pub fn right(self, right: impl Into<Line<'static>>) -> Self {
        Self {
            right: right.into(),
            ..self
        }
    }
}

/// Clears a place in the middle of `area`, draws a border around it and returns the inside.
pub fn frame(buf: &mut Buffer, area: Rect, (title, keys): (&str, &str), height: u16) -> Rect {
    let width = area.width.saturating_sub(2).min(78);
    let height = height.min(area.height);
    let frame = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    let accent = Style::new().fg(ACCENT).bold();
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(accent)
        .title(Line::styled(format!(" {title} "), accent))
        .title_bottom(Line::styled(format!(" {keys} "), MUTED));
    Clear.render(frame, buf);
    let inner = block.inner(frame);
    block.render(frame, buf);
    inner
}

/// Draws a sheet in the middle of `area`, as tall as its rows allow, scrolled so that row `at`
/// shows. That row is lit when `cursor` is set.
pub fn draw(
    buf: &mut Buffer,
    area: Rect,
    (title, keys): (&str, &str),
    rows: &[Row],
    at: usize,
    cursor: bool,
) {
    let inner = frame(buf, area, (title, keys), rows.len() as u16 + 2);
    let visible = usize::from(inner.height);
    let top = (at + 1).saturating_sub(visible);
    if rows.len() > visible {
        let place = Line::styled(format!(" {}/{} ", at + 1, rows.len()), MUTED);
        let edge = Rect::new(inner.x, inner.y - 1, inner.width, 1);
        Paragraph::new(place.right_aligned()).render(edge, buf);
    }
    for (i, row) in rows.iter().enumerate().skip(top).take(visible) {
        let line = Rect::new(inner.x, inner.y + (i - top) as u16, inner.width, 1);
        let right = row.right.width() as u16;
        let left = Rect {
            x: line.x + 1,
            width: line.width.saturating_sub(right + 2 + u16::from(right > 0)),
            ..line
        };
        Paragraph::new(row.left.clone()).render(left, buf);
        let right = Rect {
            width: line.width.saturating_sub(1),
            ..line
        };
        Paragraph::new(row.right.clone().right_aligned()).render(right, buf);
        if cursor && i == at {
            buf.set_style(line, Style::new().bg(TINT));
        }
    }
}

/// A line of text in a sheet, coloured as a warning.
pub fn warning(text: impl Into<String>, color: Color) -> Row {
    Row::new(Line::styled(text.into(), Style::new().fg(color).bold()))
}

/// The server's version of workouts that changed there too; `None` when one is gone.
pub type Conflicts = BTreeMap<PlanKey, Option<PlanEvent>>;

#[derive(Default)]
pub struct Folds {
    pub open: BTreeSet<PlanKey>,
    pub closed: BTreeSet<NaiveDate>,
}
pub fn monday(c: &Change) -> NaiveDate {
    let date = c.base.as_ref().or(c.now.as_ref()).unwrap().day();
    date - Days::new(u64::from(date.weekday().num_days_from_monday()))
}
fn details(c: &Change, server: Option<&PlanEvent>) -> Vec<Row> {
    let mut rows = vec![];
    let mut add = |side: &str, e: &PlanEvent, color| {
        let hard = clock(e.metrics.zones[2..].iter().sum());
        rows.push(
            Row::new(Line::styled(
                format!(
                    "  {side} · {}  {}",
                    e.start.format("%a %m-%d %H:%M"),
                    e.name
                ),
                color,
            ))
            .right(format!("{hard} hard")),
        );
        for l in e.description.lines().filter(|l| !l.trim().is_empty()) {
            let chars = l.chars().collect::<Vec<_>>();
            for chunk in chars.chunks(64) {
                rows.push(Row::new(Line::styled(
                    format!("    {}", chunk.iter().collect::<String>()),
                    MUTED,
                )));
            }
        }
    };
    if let Some(before) = &c.base {
        add("Before", before, PLAN)
    }
    if let Some(e) = server {
        add("Server", e, ORANGE)
    }
    if let Some(after) = &c.now {
        add("Draft", after, EASY)
    } else {
        rows.push(warning("  Draft · delete workout", HARD))
    }
    rows
}
/// The draft as a list of changes by day, with what it does to each week below.
pub fn review(
    base: &Report,
    report: &Report,
    changes: &Changes,
    conflicts: &Conflicts,
    folds: &Folds,
) -> Vec<(Option<PlanKey>, Row)> {
    let mut list: Vec<(&PlanKey, &Change)> = changes.iter().collect();
    list.sort_by_key(|(key, c)| {
        let first = c.base.as_ref().or(c.now.as_ref()).map(|e| e.start);
        (first, **key)
    });
    let mut rows = vec![];
    for group in list.chunk_by(|a, b| monday(a.1) == monday(b.1)) {
        let date = monday(group[0].1);
        let folded = folds.closed.contains(&date);
        let icon = if folded { "▸" } else { "▾" };
        let label = format!(
            "{icon} Week {} · {}",
            date.iso_week().week(),
            date.format("%b %d")
        );
        rows.push((
            None,
            Row {
                week: Some(date),
                ..Row::new(Line::styled(label, ACCENT))
                    .right(crate::planner::count(group.len(), "change"))
            },
        ));
        if folded {
            continue;
        }
        for &(key, c) in group {
            let conflict = conflicts.get(key).map(Option::as_ref);
            rows.push((Some(*key), change_row(c, conflict)));
            if folds.open.contains(key) {
                rows.extend(
                    details(c, conflict.flatten())
                        .into_iter()
                        .map(|r| (None, r)),
                );
            }
        }
    }
    rows.push((None, Row::default()));
    let effects = effects(base, report, |week| report.weeks[week].drafted);
    rows.extend(effects.into_iter().map(|row| (None, row)));
    rows
}

/// Load and easy/hard of some weeks, and Form at the end of the last.
pub fn effects(base: &Report, report: &Report, weeks: impl Fn(usize) -> bool) -> Vec<Row> {
    let muted = |text: &str| Span::styled(text.to_string(), MUTED);
    let share = |t: &Totals| {
        t.easy_share().map_or("–".into(), |easy| {
            format!("{:.0}/{:.0}", easy.round(), 100.0 - easy.round())
        })
    };
    let mut rows = Vec::new();
    let mut form = None;
    for (i, (old, new)) in base.weeks.iter().zip(&report.weeks).enumerate() {
        if !weeks(i) {
            continue;
        }
        rows.push(Row::new(vec![
            Span::raw(format!("{}  ", new.start.format("%m-%d"))),
            muted("load "),
            Span::raw(format!(
                "{} → {}   ",
                old.plan.show_load(),
                new.plan.show_load()
            )),
            muted("easy/hard "),
            Span::raw(format!("{} → {}", share(&old.plan), share(&new.plan))),
        ]));
        let last = |r: &Report| {
            (7 * i..7 * i + 7)
                .rev()
                .find_map(|d| r.days[d].map(|c| (d, c)))
        };
        if let Some((day, after)) = last(report) {
            let before = last(base).map_or("–".into(), |(_, c)| signed(c.form()));
            form = Some(Row::new(vec![
                Span::raw(format!("{}  ", report.date(day).format("%m-%d"))),
                muted("Form "),
                Span::raw(format!("{before} → {}", signed(after.form()))),
            ]));
        }
    }
    rows.extend(form);
    rows
}

fn change_row(change: &Change, conflict: Option<Option<&PlanEvent>>) -> Row {
    let day = |e: &PlanEvent| e.start.format("%a %m-%d").to_string();
    let size = |e: &PlanEvent| {
        let load = e.metrics.load.map_or("L?".into(), |l| format!("L{l:.0}"));
        (clock(e.metrics.secs), load)
    };
    let (symbol, color) = match change.mark() {
        Mark::New => ("+", EASY),
        Mark::Changed | Mark::None => ("~", ACCENT),
        Mark::Moved => ("↷", PLAN),
        Mark::Deleted => ("-", HARD),
    };
    let mut left = vec![Span::styled(
        format!("{symbol} "),
        Style::new().fg(color).bold(),
    )];
    let right = match (&change.base, &change.now) {
        (Some(base), Some(now)) => {
            let mut text = day(base);
            if base.day() != now.day() {
                text += &format!(" → {}", day(now));
            }
            text += &format!("  {}", base.name);
            if base.name != now.name {
                text += &format!(" → {}", now.name);
            }
            left.push(Span::raw(text));
            let ((t0, l0), (t1, l1)) = (size(base), size(now));
            let mut parts = Vec::new();
            for (a, b) in [(t0, t1), (l0, l1)] {
                if a != b {
                    parts.push(format!("{a} → {b}"));
                }
            }
            if parts.is_empty() && base.description != now.description {
                parts.push("text changed".into());
            }
            parts.join(" · ")
        }
        (Some(e), None) | (None, Some(e)) => {
            left.push(Span::raw(format!("{}  {}", day(e), e.name)));
            let (time, load) = size(e);
            format!("{time} · {load}")
        }
        (None, None) => String::new(),
    };
    let Some(theirs) = conflict else {
        return Row::new(left).right(right);
    };
    left[0] = Span::styled("! ", Style::new().fg(HARD).bold());
    let there = match theirs {
        Some(e) if e.paired => format!("Completed · {} {}", day(e), e.name),
        Some(e) => format!("there: {} {} {}", day(e), e.name, size(e).0),
        None => "deleted there".into(),
    };
    Row::new(left).right(Line::styled(there, ORANGE))
}
