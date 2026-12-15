//! Weekly changes relative to the draft as it stood before opening an editor.
use crate::{
    data::Report,
    interactive::View,
    planner::Mode,
    ui::{self, ACTUAL, EASY, HARD, MUTED, PLAN, signed},
};
use ratatui::text::{Line, Span};

fn form_at(report: &Report, d: usize) -> Option<f64> {
    report
        .days
        .get(d)
        .copied()
        .flatten()
        .or_else(|| report.forecast.get(d).copied().flatten())
        .map(|c| c.form())
}

pub fn sunday(report: &Report, week: usize) -> Option<f64> {
    form_at(report, week * 7 + 6)
}

/// Keep both sides on the same date, even in a week with no Sunday workout.
pub fn form_change(
    before: &Report,
    after: &Report,
    week: usize,
) -> Option<(usize, Option<f64>, f64)> {
    (week * 7..week * 7 + 7).rev().find_map(|day| {
        let new = form_at(after, day)?;
        Some((day, form_at(before, day).map(f64::round), new.round()))
    })
}

pub fn summary(before: &Report, after: &Report, w: usize) -> Line<'static> {
    let a = &before.weeks[w].plan;
    let b = &after.weeks[w].plan;
    let form = |r: &Report| sunday(r, w).map_or_else(|| "?".into(), signed);
    let minutes = |n: f64| format!("{n:.0}");
    let mut parts = vec![ui::badge(
        &after.weeks[w].start.format("%d %b").to_string(),
        PLAN,
    )];
    for (label, old, new, color) in [
        ("load", a.show_load(), b.show_load(), PLAN),
        ("km", format!("{:.1}", a.km), format!("{:.1}", b.km), ACTUAL),
        ("easy", minutes(a.easy), minutes(b.easy), EASY),
        ("hard", minutes(a.hard), minutes(b.hard), HARD),
        ("Sun Form", form(before), form(after), ui::ACCENT),
    ] {
        parts.push(Span::styled(format!(" {label} "), MUTED));
        if old != new {
            parts.push(Span::styled(format!("{old}→"), MUTED));
        }
        parts.push(Span::styled(new, color));
    }
    Line::from(parts)
}

impl View {
    pub fn impact(&self) -> Option<Line<'static>> {
        let w = match &self.mode {
            Mode::Batch(batch) => {
                let (day, edits) = batch.preview();
                let mut draft = self.draft.clone();
                draft.apply(self.at(), &self.base.events, edits);
                let after = self.base.drafted(&draft.changes);
                return Some(summary(
                    &self.report,
                    &after,
                    self.report.day_index(day)? / 7,
                ));
            }
            Mode::Propose(p) => self.report.day_index(p.day())? / 7,
            Mode::Week(p) => p.at,
            Mode::Build(b) => b.target(),
            Mode::Steps(_) | Mode::Carry(_) | Mode::Pick(_) => self.day / 7,
            _ => return None,
        };
        let before = if self.draft.changes.is_empty() {
            &self.base
        } else {
            &self.base.drafted(&self.draft.changes)
        };
        Some(summary(before, &self.report, w))
    }
}
