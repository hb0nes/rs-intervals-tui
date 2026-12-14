use std::cmp::Ordering;

use crate::keys;
use chrono::Datelike;
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Style, Stylize},
    symbols::border,
    text::{Line, Span},
    widgets::{Block, BorderType, Paragraph, Widget},
};

use crate::{
    data::{Day, Planned, Report, Run, Session, Totals},
    draft::Mark,
    ui::{ACCENT, ACTUAL, EASY, EDGE, FATIGUE, HARD, MUTED, ORANGE, PLAN, TINT, ZONES, panel},
};

/// Narrowest card that still fits "6:14/km  147 bpm".
const CARD: u16 = 19;
const CARD_HEIGHT: u16 = 13;
/// Seven days plus the week summary.
const SLOTS: usize = 8;

/// The workout under the cursor: a day, and one of its `Day::pairs`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pick {
    pub day: usize,
    pub pair: usize,
    /// First and last day of a selection around the cursor.
    pub span: Option<(usize, usize)>,
    pub marks: Option<[bool; 7]>,
}

impl Pick {
    pub fn spans(&self, day: usize) -> bool {
        if let Some(marks) = self.marks {
            return day / 7 == self.day / 7 && marks[day % 7];
        }
        self.span.is_some_and(|(a, b)| (a..=b).contains(&day))
    }
}

impl From<usize> for Pick {
    fn from(day: usize) -> Self {
        Self {
            day,
            ..Self::default()
        }
    }
}

const TINT_STYLE: Style = Style::new().bg(TINT);

pub(crate) const DASHED: border::Set = border::Set {
    vertical_left: "╎",
    vertical_right: "╎",
    horizontal_top: "╌",
    horizontal_bottom: "╌",
    ..border::ROUNDED
};

pub(crate) fn zone_color(zone: u8) -> Color {
    zone.checked_sub(1)
        .and_then(|z| ZONES.get(usize::from(z)))
        .copied()
        .unwrap_or(EDGE)
}

/// Zone profile: columns follow time, but every step keeps a column so short recoveries still
/// split the reps; taller and warmer is harder.
pub(crate) fn profile(buf: &mut Buffer, area: Rect, segments: &[(f64, u8)]) {
    const HEIGHT: [f64; 8] = [0.15, 0.25, 0.42, 0.6, 0.75, 0.88, 1.0, 1.0];
    if area.height == 0 {
        return;
    }
    for (x, zone) in (area.x..).zip(spread(segments, area.width)) {
        let eighths =
            (HEIGHT[usize::from(zone.min(7))] * 8.0 * f64::from(area.height)).round() as u16;
        for row in 0..area.height {
            let fill = eighths.saturating_sub(8 * row).min(8);
            if fill > 0 {
                buf[(x, area.bottom() - 1 - row)]
                    .set_symbol(ratatui::symbols::bar::NINE_LEVELS.level(fill))
                    .set_fg(zone_color(zone));
            }
        }
    }
}

/// Adjacent runs of one zone become one.
fn coalesce(segments: impl IntoIterator<Item = (f64, u8)>) -> Vec<(f64, u8)> {
    let mut runs: Vec<(f64, u8)> = Vec::new();
    for (secs, zone) in segments {
        match runs.last_mut() {
            Some(last) if last.1 == zone => last.0 += secs,
            _ => runs.push((secs, zone)),
        }
    }
    runs
}

/// One zone per column. Runs of one zone merge, then each run gets its share of the width but
/// never less than a column. When runs outnumber columns, the run that stands out least (its
/// time times the squared zone gap to a neighbour) folds into that neighbour, so a short walk
/// between reps outlasts a warm-up wobble.
fn spread(segments: &[(f64, u8)], width: u16) -> Vec<u8> {
    let mut runs = coalesce(segments.iter().copied().filter(|s| s.0 > 0.0));
    let width = usize::from(width);
    if runs.is_empty() || width == 0 {
        return Vec::new();
    }
    while runs.len() > width {
        let cost = |(i, j): (usize, usize)| {
            let gap = f64::from(runs[i].1.abs_diff(runs[j].1));
            runs[i].0 * gap * gap
        };
        let (i, j) = (0..runs.len())
            .flat_map(|i| [i.wrapping_sub(1), i + 1].map(|j| (i, j)))
            .filter(|&(_, j)| j < runs.len())
            .min_by(|&a, &b| cost(a).total_cmp(&cost(b)))
            .expect("two runs or more");
        runs[j].0 += runs[i].0;
        runs.remove(i);
        runs = coalesce(runs);
    }
    let total: f64 = runs.iter().map(|r| r.0).sum();
    // Rounding error goes to the longest runs, where a column more or less shows least,
    // so equal reps stay equal.
    let target: Vec<f64> = runs.iter().map(|r| r.0 / total * width as f64).collect();
    let mut counts: Vec<usize> = target.iter().map(|t| (t.round() as usize).max(1)).collect();
    let longest = |counts: &[usize], a: &usize, b: &usize| {
        counts[*a]
            .cmp(&counts[*b])
            .then(target[*a].total_cmp(&target[*b]))
    };
    loop {
        let used: usize = counts.iter().sum();
        match used.cmp(&width) {
            Ordering::Equal => break,
            Ordering::Less => {
                let i = (0..runs.len()).max_by(|a, b| longest(&counts, a, b));
                counts[i.expect("runs exist")] += 1;
            }
            Ordering::Greater => {
                // Of the longest, trim the one with the least time behind it.
                let i = (0..runs.len()).filter(|&i| counts[i] > 1).max_by(|a, b| {
                    counts[*a]
                        .cmp(&counts[*b])
                        .then(target[*b].total_cmp(&target[*a]))
                });
                counts[i.expect("runs fit the width")] -= 1;
            }
        }
    }
    runs.iter()
        .zip(counts)
        .flat_map(|(run, n)| std::iter::repeat_n(run.1, n))
        .collect()
}

trait Level {
    fn level(&self, eighths: u16) -> &'static str;
}

impl Level for ratatui::symbols::bar::Set<'static> {
    fn level(&self, eighths: u16) -> &'static str {
        [
            self.empty,
            self.one_eighth,
            self.one_quarter,
            self.three_eighths,
            self.half,
            self.five_eighths,
            self.three_quarters,
            self.seven_eighths,
            self.full,
        ][usize::from(eighths.min(8))]
    }
}

pub(crate) fn clock(secs: f64) -> String {
    let minutes = (secs / 60.0).round() as u32;
    if minutes < 60 {
        format!("{minutes}m")
    } else {
        format!("{}h{:02}m", minutes / 60, minutes % 60)
    }
}

pub(crate) fn pace(secs_per_km: f64) -> String {
    let secs = secs_per_km.round() as u32;
    format!("{}:{:02}", secs / 60, secs % 60)
}

pub(crate) fn compliance_color(value: f64) -> Color {
    match (value - 100.0).abs() {
        d if d <= 15.0 => EASY,
        d if d <= 30.0 => ORANGE,
        _ => HARD,
    }
}

pub(crate) fn status(
    report: &Report,
    i: usize,
    day: &Day,
    (run, plan): (Option<usize>, Option<usize>),
) -> (String, Color) {
    if let Some((text, color)) = plan.and_then(|p| match day.plans[p].mark {
        Mark::None => None,
        Mark::New => Some(("+ new", EASY)),
        Mark::Changed => Some(("~ changed", ACCENT)),
        Mark::Moved => Some(("↷ moved", PLAN)),
        Mark::Deleted => Some(("- deleted", HARD)),
    }) {
        return (text.into(), color);
    }
    match (run.map(|r| &day.runs[r]), plan) {
        (Some(run), Some(_)) if run.plan.is_some() => run
            .compliance
            .filter(|&c| c > 0.0)
            .map_or(("✓".into(), EASY), |c| {
                (format!("✓ {c:.0}%"), compliance_color(c))
            }),
        (Some(_), Some(_)) => ("unpaired".into(), MUTED),
        (Some(_), None) => ("unplanned".into(), MUTED),
        (None, Some(_)) => match report.today_index.map(|t| i.cmp(&t)) {
            Some(Ordering::Less) => ("✗ missed".into(), HARD),
            Some(Ordering::Equal) => ("today".into(), ACTUAL),
            _ => ("~ planned".into(), MUTED),
        },
        (None, None) => (String::new(), MUTED),
    }
}

/// Puts a draft marker before a planned workout's time, taking the colour out of a deleted one.
fn draft_mark(buf: &mut Buffer, mark: Mark, (x, y): (u16, u16), dim: Rect) {
    let (symbol, color) = match mark {
        Mark::None => return,
        Mark::New => ("+", EASY),
        Mark::Changed => ("~", ACCENT),
        Mark::Moved => ("↷", PLAN),
        Mark::Deleted => ("-", HARD),
    };
    if mark == Mark::Deleted {
        buf.set_style(dim, EDGE);
    }
    buf[(x, y)]
        .set_symbol(symbol)
        .set_style(Style::new().fg(color).bold());
}

fn lines(day: &Day) -> u16 {
    day.pairs()
        .iter()
        .map(|(r, p)| u16::from(r.is_some()) + u16::from(p.is_some()))
        .sum::<u16>()
        .max(1)
}

/// Moves through the week's days laid out `cols` to a row, wrapping at every edge.
pub(crate) fn step(slot: usize, direction: char, cols: usize) -> usize {
    let cols = cols.max(1);
    match direction {
        keys::L => (slot + 1) % 7,
        keys::H => (slot + 6) % 7,
        keys::J if slot + cols < 7 => slot + cols,
        keys::J => slot % cols,
        keys::K if slot >= cols => slot - cols,
        keys::K => (slot % cols..7).step_by(cols).next_back().unwrap_or(slot),
        _ => slot,
    }
}

pub(crate) fn columns(width: u16) -> usize {
    usize::from((width.saturating_sub(4) + 1) / (CARD + 1)).clamp(1, SLOTS)
}

fn card_rows(report: &Report, width: u16, week: usize) -> Vec<(u16, u16)> {
    let cols = columns(width);
    let mut y = 1;
    (0..SLOTS)
        .step_by(cols)
        .map(|start| {
            let full = (start..(start + cols).min(7)).any(|slot| {
                let i = week * 7 + slot;
                !report.calendar[i].runs.is_empty() || report.today_index.is_some_and(|t| i <= t)
            });
            let h = if full { CARD_HEIGHT } else { 6 };
            let row = (y, h);
            y += h + 1;
            row
        })
        .collect()
}

pub fn height(report: &Report, width: u16, cards: bool, week: usize) -> u16 {
    if cards {
        let (y, h) = *card_rows(report, width, week).last().unwrap();
        y + h + 1
    } else {
        report.calendar[week * 7..week * 7 + 7]
            .iter()
            .map(lines)
            .sum::<u16>()
            + 5
    }
}

pub fn selected_rows(report: &Report, width: u16, cards: bool, pick: Pick) -> (u16, u16) {
    let week = pick.day / 7;
    if cards {
        return card_rows(report, width, week)[pick.day % 7 / columns(width)];
    }
    let pairs = report.calendar[pick.day].pairs();
    let lines_in_pair =
        |&(r, p): &(Option<usize>, Option<usize>)| u16::from(r.is_some()) + u16::from(p.is_some());
    let y = 2
        + report.calendar[week * 7..pick.day]
            .iter()
            .map(lines)
            .sum::<u16>()
        + pairs.iter().take(pick.pair).map(lines_in_pair).sum::<u16>();
    (y, pairs.get(pick.pair).map_or(1, lines_in_pair))
}

pub fn render(report: &Report, area: Rect, buf: &mut Buffer, pick: Option<Pick>, cards: bool) {
    let week = pick
        .map(|p| p.day / 7)
        .or(report.current)
        .unwrap_or(0)
        .min(report.weeks.len() - 1);
    let title = format!(
        "Days · week of {}",
        report.weeks[week].start.format("%m-%d")
    );
    let legend = Line::from(vec![
        Span::styled(" │ run ", ACTUAL),
        Span::styled("╎ plan ", PLAN),
    ])
    .right_aligned();
    let block = if area.width >= 50 {
        panel(&title).title(legend)
    } else {
        panel(&title)
    };
    let inner = block.inner(area);
    block.render(area, buf);
    if cards {
        grid(report, area, buf, week, pick);
    } else {
        rows(report, inner, buf, week, pick);
    }
}

fn weekday(report: &Report, i: usize) -> String {
    report.date(i).format("%a %d").to_string()
}

fn sides(buf: &mut Buffer, area: Rect, left: Line<'_>, right: Line<'_>) {
    Paragraph::new(left).render(area, buf);
    Paragraph::new(right.right_aligned()).render(area, buf);
}

fn longest(report: &Report, week: usize) -> f64 {
    report.calendar[7 * week..7 * week + 7]
        .iter()
        .flat_map(|d| {
            d.runs
                .iter()
                .map(|r| &r.session)
                .chain(d.plans.iter().map(|p| &p.session))
        })
        .map(|s| s.secs)
        .fold(1.0, f64::max)
}

fn rows(report: &Report, inner: Rect, buf: &mut Buffer, week: usize, pick: Option<Pick>) {
    let x0 = inner.x + 1;
    let w = inner.width.saturating_sub(1);
    let kind = w >= 64;
    let km = w >= 44;
    let load = w >= 76;
    let rail_x = x0 + 8;
    let time_x = rail_x + 2 + if kind { 5 } else { 0 };
    let km_x = time_x + 6;
    let load_x = km_x + if km { 9 } else { 0 };
    let profile_x = load_x + if load { 6 } else { 0 };
    let room = (x0 + w).saturating_sub(profile_x);
    let profile_w = room.saturating_sub(28).min(20);
    let detail_x = profile_x + if profile_w > 0 { profile_w + 2 } else { 0 };
    let detail_w = (x0 + w).saturating_sub(detail_x);
    let put = |buf: &mut Buffer, x: u16, y: u16, w: u16, line: Line<'_>| {
        if x + w <= inner.right() && w > 0 {
            Paragraph::new(line).render(Rect::new(x, y, w, 1), buf);
        }
    };
    let header = Style::new().fg(MUTED).bold();
    put(buf, x0, inner.y, 4, Line::styled("Day", header));
    put(
        buf,
        time_x,
        inner.y,
        5,
        Line::styled("Time", header).right_aligned(),
    );
    if km {
        put(
            buf,
            km_x,
            inner.y,
            7,
            Line::styled("Km", header).right_aligned(),
        );
    }
    if load {
        put(buf, load_x, inner.y, 4, Line::styled("Load", header));
    }
    put(
        buf,
        profile_x,
        inner.y,
        profile_w,
        Line::styled("Zones ∝ time", header),
    );
    put(
        buf,
        detail_x,
        inner.y,
        detail_w,
        Line::styled("Pace · HR", header),
    );

    let longest = longest(report, week);
    let mut y = inner.y + 1;
    for i in 7 * week..7 * week + 7 {
        let day = &report.calendar[i];
        let pairs = day.pairs();
        let picked = picked(pick, i, pairs.len());
        let is_today = report.today_index == Some(i);
        let base = if picked.is_some() {
            Style::new().fg(ACCENT).bold()
        } else if is_today {
            Style::new().fg(ACTUAL).bold()
        } else {
            Style::new()
        };
        let mark = if is_today { "›" } else { " " };
        let first_row = y;
        put(
            buf,
            x0 - 1,
            y,
            8,
            Line::styled(format!("{mark}{}", weekday(report, i)), base),
        );
        // The cursor covers one workout: its plan line, its run line, or both.
        let highlight = |buf: &mut Buffer, from: u16, to: u16| {
            buf[(x0 - 1, from)].set_symbol("▶").set_style(base);
            buf.set_style(Rect::new(inner.x, from, inner.width, to - from), TINT_STYLE);
        };
        if pairs.is_empty() {
            put(buf, rail_x, y, 4, Line::styled("rest", EDGE));
            y += 1;
            if picked.is_some() {
                highlight(buf, y - 1, y);
            }
        }
        for (k, &pair) in pairs.iter().enumerate() {
            let first_row = y;
            let is_picked = picked == Some(k);
            let bold = |style: Style| if is_picked { style.bold() } else { style };
            let (status, status_color) = status(report, i, day, pair);
            let plan = pair.1.map(|p| (&day.plans[p].session, PLAN, "╎", "plan"));
            let run = pair.0.map(|r| (&day.runs[r].session, ACTUAL, "│", "run"));
            let entries: Vec<_> = plan.into_iter().chain(run).collect();
            for (n, (session, color, rail, word)) in entries.iter().copied().enumerate() {
                let style = bold(Style::new().fg(color));
                let rail = if kind {
                    format!("{rail} {word}")
                } else {
                    rail.into()
                };
                put(buf, rail_x, y, time_x - rail_x, Line::styled(rail, style));
                put(
                    buf,
                    time_x,
                    y,
                    5,
                    Line::styled(clock(session.secs), style).right_aligned(),
                );
                if km {
                    let value = format!("{:.1} km", session.km);
                    put(buf, km_x, y, 7, Line::styled(value, style).right_aligned());
                }
                if load {
                    let none = if color == PLAN { "L?" } else { "–" };
                    let value = session.load.map_or(none.into(), |l| format!("L{l:.0}"));
                    put(buf, load_x, y, 4, Line::styled(value, style));
                }
                if profile_w > 0 {
                    let width = ((f64::from(profile_w) * session.secs / longest).round() as u16)
                        .clamp(1, profile_w);
                    profile(buf, Rect::new(profile_x, y, width, 1), &session.profile);
                }
                let mark = pair.1.filter(|_| color == PLAN).map(|p| day.plans[p].mark);
                let last = n + 1 == entries.len();
                let status_w = if last {
                    status.chars().count() as u16 + 1
                } else {
                    0
                };
                let text_w = detail_w.saturating_sub(status_w);
                let details = if color == PLAN {
                    let copies = copies(day, pair.1);
                    let room = usize::from(text_w).saturating_sub(copies.chars().count());
                    let name: String = session.name.chars().take(room).collect();
                    Line::from(vec![Span::styled(name, style), Span::styled(copies, MUTED)])
                } else {
                    let run = &day.runs[pair.0.unwrap_or_default()];
                    run_line(run, style, text_w)
                };
                put(buf, detail_x, y, text_w, details);
                let row = Rect::new(rail_x, y, inner.right() - rail_x, 1);
                draft_mark(buf, mark.unwrap_or_default(), (time_x - 1, y), row);
                if last {
                    put(
                        buf,
                        detail_x,
                        y,
                        detail_w,
                        Line::styled(status.clone(), Style::new().fg(status_color).bold())
                            .right_aligned(),
                    );
                }
                y += 1;
            }
            if is_picked {
                highlight(buf, first_row, y);
            }
        }
        if pick.is_some_and(|p| p.spans(i)) {
            let rows = Rect::new(inner.x, first_row, inner.width, y - first_row);
            buf.set_style(rows, TINT_STYLE);
            buf[(x0 - 1, first_row)]
                .set_symbol(if picked.is_some() { "◆" } else { "✓" })
                .set_fg(ACCENT);
        }
    }
    let week_data = &report.weeks[week];
    let pair = |label: &str, actual: String, plan: String| {
        vec![
            Span::styled(format!("{label} "), MUTED),
            Span::styled(actual, ACTUAL),
            Span::styled("/", EDGE),
            Span::styled(plan, PLAN),
            Span::raw("   "),
        ]
    };
    let summary = [
        vec![Span::styled(
            format!("Week {}   ", week_data.start.iso_week().week()),
            Style::new().bold(),
        )],
        pair(
            "Time",
            clock(week_data.actual.hours * 3_600.0),
            clock(week_data.plan.hours * 3_600.0),
        ),
        pair(
            "Dist",
            format!("{:.0}", week_data.actual.km),
            format!("{:.0} km", week_data.plan.km),
        ),
        pair(
            "Load",
            format!("{:.0}", week_data.actual.load),
            week_data.plan.show_load(),
        ),
    ]
    .concat();
    put(buf, x0, inner.bottom() - 1, w, Line::from(summary));
}

/// The pair under the cursor on day `i`, if the cursor is on that day.
fn picked(pick: Option<Pick>, i: usize, pairs: usize) -> Option<usize> {
    pick.filter(|p| p.day == i)
        .map(|p| p.pair.min(pairs.saturating_sub(1)))
}

/// " ×2" behind a planned workout that is on the day more than once.
fn copies(day: &Day, plan: Option<usize>) -> String {
    match plan.map_or(1, |p| day.copies(p)) {
        0 | 1 => String::new(),
        n => format!(" ×{n}"),
    }
}

fn run_line(run: &Run, style: Style, width: u16) -> Line<'static> {
    let mut spans = Vec::new();
    if let Some(speed) = run.speed.filter(|&s| s > 0.0) {
        spans.push(Span::styled(format!("{}/km", pace(1_000.0 / speed)), style));
    }
    if let Some(hr) = run.hr.filter(|_| width >= 16) {
        spans.push(Span::styled(format!("  {hr:.0} bpm"), style.fg(FATIGUE)));
    }
    Line::from(spans)
}

fn grid(report: &Report, area: Rect, buf: &mut Buffer, week: usize, pick: Option<Pick>) {
    let cols = columns(area.width);
    let room = area.width.saturating_sub(4);
    let width = (room.saturating_sub(cols as u16 - 1) / cols as u16).max(1);
    let pad = 2 + (room.saturating_sub(cols as u16 * width + cols as u16 - 1)) / 2;
    let rows = card_rows(report, area.width, week);
    for slot in 0..SLOTS {
        let (row, col) = (slot / cols, slot % cols);
        let rect = Rect::new(
            area.x + pad + col as u16 * (width + 1),
            area.y + rows[row].0,
            width,
            rows[row].1,
        );
        if slot == 7 {
            week_card(report, week, rect, buf);
        } else {
            let i = 7 * week + slot;
            day_card(report, i, rect, buf, pick);
            // The picked day is tinted, with a bar in the gutter to its left.
            if pick.is_some_and(|p| p.day == i || p.spans(i)) {
                buf.set_style(rect, TINT_STYLE);
            }
            if pick.is_some_and(|p| p.day == i) {
                for y in rect.y..rect.bottom() {
                    buf[(rect.x - 1, y)].set_symbol("┃").set_fg(ACCENT);
                }
            }
        }
    }
}

fn day_card(report: &Report, i: usize, area: Rect, buf: &mut Buffer, pick: Option<Pick>) {
    let day = &report.calendar[i];
    let pairs = day.pairs();
    let picked = picked(pick, i, pairs.len());
    let is_selected = picked.is_some();
    // A card has room for one workout: the one under the cursor, or the day's first.
    let shown = picked.unwrap_or(0);
    let pair = pairs.get(shown).copied().unwrap_or((None, None));
    let is_today = report.today_index == Some(i);
    let (status, status_color) = status(report, i, day, pair);
    let mark = if pick.is_some_and(|p| p.spans(i)) {
        if is_selected { "◆" } else { "✓" }
    } else if is_selected {
        "▶"
    } else if is_today {
        "›"
    } else {
        " "
    };
    let style = if is_selected {
        Style::new().fg(ACCENT).bold()
    } else if is_today {
        Style::new().fg(ACTUAL).bold()
    } else {
        Style::new().bold()
    };
    sides(
        buf,
        Rect { height: 1, ..area },
        Line::styled(format!("{mark}{}", weekday(report, i)), style),
        Line::styled(status, Style::new().fg(status_color).bold()),
    );
    if day.is_rest() {
        Paragraph::new("rest").centered().fg(EDGE).render(
            Rect::new(area.x, area.y + area.height / 2, area.width, 1),
            buf,
        );
        return;
    }
    let run_area = Rect::new(area.x, area.y + 1, area.width, 7);
    let plan_area = Rect::new(area.x, area.bottom() - 5, area.width, 5);
    match pair.0 {
        Some(r) => run_card(&day.runs[r], run_area, buf, is_selected),
        None if pair.1.is_some_and(|p| day.plans[p].mark != Mark::Deleted)
            && report.today_index.is_some_and(|t| i <= t) =>
        {
            let (hint, color) = if Some(i) == report.today_index {
                ("not run yet", MUTED)
            } else {
                ("no run", HARD)
            };
            Paragraph::new(hint)
                .centered()
                .fg(color)
                .render(Rect::new(area.x, area.y + 4, area.width, 1), buf);
        }
        None => {}
    }
    if let Some(p) = pair.1 {
        let missed = pair.0.is_none() && report.today_index.is_some_and(|t| i < t);
        let copies = copies(day, pair.1);
        plan_card(&day.plans[p], &copies, plan_area, buf, missed);
        let title = (plan_area.x + 1, plan_area.y);
        draft_mark(buf, day.plans[p].mark, title, plan_area);
    }
    if pairs.len() > 1 {
        let bottom = if pair.1.is_some() {
            plan_area
        } else {
            run_area
        };
        let count = format!(" {}/{} ", shown + 1, pairs.len());
        let width = count.chars().count() as u16;
        let x = bottom.right().saturating_sub(width + 1).max(bottom.x);
        buf.set_string(x, bottom.bottom() - 1, count, Style::new().fg(MUTED).bold());
    }
}

fn card_block<'a>(session: &Session, color: Color, bold: bool) -> Block<'a> {
    let edge = if bold {
        Style::new().fg(color).bold()
    } else {
        Style::new().fg(color)
    };
    let text = if color == PLAN {
        Style::new().fg(PLAN).bold()
    } else {
        Style::new().bold()
    };
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(edge)
        .title(Line::styled(format!(" {} ", clock(session.secs)), text))
        .title(Line::styled(format!(" {:.1} km ", session.km), text).right_aligned())
}

fn run_card(run: &Run, area: Rect, buf: &mut Buffer, selected: bool) {
    let block = card_block(&run.session, ACTUAL, selected);
    let inner = block.inner(area);
    block.render(area, buf);
    let line = |y: u16| Rect::new(inner.x, inner.y + y, inner.width, 1);
    let speed = run.speed.filter(|&s| s > 0.0);
    sides(
        buf,
        line(0),
        Line::styled(
            speed.map_or("–".into(), |s| format!("{}/km", pace(1_000.0 / s))),
            ACTUAL,
        ),
        Line::styled(
            run.hr.map_or(String::new(), |hr| format!("{hr:.0} bpm")),
            FATIGUE,
        ),
    );
    sides(
        buf,
        line(1),
        Line::raw(run.session.load.map_or("–".into(), |l| format!("L{l:.0}"))),
        Line::styled(
            run.gap
                .filter(|&g| g > 0.0)
                .map_or(String::new(), |g| format!("GAP {}", pace(1_000.0 / g))),
            MUTED,
        ),
    );
    profile(
        buf,
        Rect {
            height: 2,
            ..line(2)
        },
        &run.session.profile,
    );
    Paragraph::new(run.session.name.as_str())
        .fg(MUTED)
        .render(line(4), buf);
}

fn plan_card(plan: &Planned, copies: &str, area: Rect, buf: &mut Buffer, missed: bool) {
    let block = card_block(&plan.session, PLAN, false)
        .border_set(DASHED)
        .border_style(if missed { HARD } else { PLAN });
    let inner = block.inner(area);
    block.render(area, buf);
    profile(buf, Rect { height: 2, ..inner }, &plan.session.profile);
    let name = Rect::new(inner.x, inner.y + 2, inner.width, 1);
    let load = plan
        .session
        .load
        .map_or(" L?".into(), |l| format!(" L{l:.0}"));
    let room =
        usize::from(inner.width).saturating_sub(load.chars().count() + copies.chars().count());
    sides(
        buf,
        name,
        Line::from(vec![
            Span::styled(
                plan.session.name.chars().take(room).collect::<String>(),
                PLAN,
            ),
            Span::styled(copies.to_string(), MUTED),
        ]),
        Line::styled(load, PLAN),
    );
}

fn week_card(report: &Report, week: usize, area: Rect, buf: &mut Buffer) {
    let data = &report.weeks[week];
    Paragraph::new(format!(" Week {}", data.start.iso_week().week()))
        .bold()
        .render(Rect { height: 1, ..area }, buf);
    let inner = Rect::new(
        area.x + 1,
        area.y,
        area.width.saturating_sub(2),
        area.height,
    );
    type Metric = (&'static str, fn(&Totals) -> f64, fn(f64) -> String);
    let metrics: [Metric; 3] = [
        ("Time", |t| t.hours * 3_600.0, clock),
        ("Dist", |t| t.km, |v| format!("{v:.0} km")),
        ("Load", |t| t.load, |v| format!("{v:.0}")),
    ];
    for (n, (label, get, show)) in metrics.into_iter().enumerate() {
        let y = inner.y + 2 + 4 * n as u16;
        let (actual, plan) = (get(&data.actual), get(&data.plan));
        let more = if label == "Load" && data.plan.partial {
            "+"
        } else {
            ""
        };
        if area.height < CARD_HEIGHT {
            sides(
                buf,
                Rect::new(inner.x, inner.y + 2 + n as u16, inner.width, 1),
                Line::styled(label, MUTED),
                Line::styled(show(plan) + more, PLAN),
            );
            continue;
        }
        let percent = (plan > 0.0).then(|| 100.0 * actual / plan);
        sides(
            buf,
            Rect::new(inner.x, y, inner.width, 1),
            Line::styled(label, Style::new().fg(MUTED).bold()),
            percent.map_or(Line::styled("–", MUTED), |p| {
                Line::styled(
                    format!("{p:.0}%"),
                    Style::new().fg(compliance_color(p)).bold(),
                )
            }),
        );
        let fill = percent.map_or(0, |p| {
            ((f64::from(inner.width) * p / 100.0).round() as u16).min(inner.width)
        });
        for x in 0..inner.width {
            let (symbol, color) = if x < fill {
                ("█", ACTUAL)
            } else {
                ("░", PLAN)
            };
            buf[(inner.x + x, y + 1)].set_symbol(symbol).set_fg(color);
        }
        Paragraph::new(Line::from(vec![
            Span::styled(show(actual), ACTUAL),
            Span::styled(" / ", EDGE),
            Span::styled(show(plan) + more, PLAN),
        ]))
        .render(Rect::new(inner.x, y + 2, inner.width, 1), buf);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{data::Lap, ui::text};
    use chrono::NaiveDate;

    pub(crate) fn session(name: &str, minutes: f64, km: f64, zones: &[(f64, u8)]) -> Session {
        Session {
            id: name.into(),
            name: name.into(),
            secs: minutes * 60.0,
            km,
            load: Some(minutes),
            profile: zones.iter().map(|&(m, z)| (m * 60.0, z)).collect(),
        }
    }

    pub(crate) fn week() -> Report {
        let mut report = Report::empty(NaiveDate::from_ymd_opt(2026, 12, 3).unwrap(), 1);
        let run = |s: Session, plan, compliance| Run {
            session: s,
            hr: Some(147.0),
            max_hr: Some(168.0),
            speed: Some(1_000.0 / 374.0),
            gap: Some(1_000.0 / 375.0),
            cadence: Some(160.0),
            compliance,
            event: None,
            plan,
            laps: vec![Lap {
                work: true,
                start: 0,
                end: 10,
                zone: Some(2),
            }],
        };
        let plan = |s: Session, done| Planned {
            session: s,
            done,
            ..Default::default()
        };
        let sub_t = [(10., 2), (10., 4), (3., 1), (10., 4), (13., 2)];
        report.calendar[8] = Day {
            runs: vec![run(
                session("Sub-T 2x10m", 46., 7.5, &sub_t),
                Some(0),
                Some(100.0),
            )],
            plans: vec![plan(session("Sub-T 2x10m", 46., 6.7, &sub_t), true)],
        };
        report.calendar[9] = Day {
            runs: vec![run(session("Lunch run", 31., 5.0, &[(31., 2)]), None, None)],
            plans: Vec::new(),
        };
        report.calendar[7]
            .plans
            .push(plan(session("Easy 40m", 40., 5.5, &[(40., 1)]), false));
        report.calendar[10]
            .plans
            .push(plan(session("Easy 50m", 50., 6.9, &[(50., 1)]), false));
        report.calendar[11]
            .plans
            .push(plan(session("Easy 45m", 45., 6.2, &[(45., 1)]), false));
        report.calendar[12].plans.push(plan(
            session("Thr 5x4m", 50., 8.4, &[(12., 2), (20., 4)]),
            false,
        ));
        report
    }

    fn draw(report: &Report, width: u16, cards: bool) -> String {
        let area = Rect::new(0, 0, width, height(report, width, cards, 1));
        let mut buf = Buffer::empty(area);
        render(report, area, &mut buf, Some(9.into()), cards);
        text(&buf, false)
    }

    #[test]
    fn rows_pair_plan_and_run_with_status_on_every_width() {
        let report = week();
        for width in [32, 68, 85, 140] {
            let plain = draw(&report, width, false);
            for needle in [
                "▶Wed 02",
                "›Thu 03",
                "rest",
                "✓ 100%",
                "unplanned",
                "✗ missed",
                "today",
                "~ planned",
                "Week 49",
            ] {
                assert!(plain.contains(needle), "{width}: missing {needle}\n{plain}");
            }
            assert!(
                plain.lines().all(|l| l.ends_with(['│', '╮', '╯'])),
                "{width}\n{plain}"
            );
            let title = plain.lines().next().unwrap();
            assert!(title.contains("Days · week of 11-30"));
            assert_eq!(title.contains("│ run ╎ plan"), width >= 50);
            if std::env::var_os("INTERVALS_PREVIEW").is_some() {
                println!("{width} columns\n{plain}");
            }
            if width >= 85 {
                assert!(
                    plain.contains("╎ plan   46m  6.7 km  L46")
                        && plain.contains("│ run    46m  7.5 km  L46"),
                    "{plain}"
                );
                assert!(plain.contains("6:14/km  147 bpm"));
            }
        }
    }

    #[test]
    fn cards_reflow_by_width_and_keep_plan_under_run() {
        let report = week();
        for (width, columns) in [(32, 1), (64, 3), (85, 4), (180, 8)] {
            assert_eq!(super::columns(width), columns);
            let plain = draw(&report, width, true);
            for needle in [
                "▶Wed 02",
                "46m",
                "7.5 km",
                "6:14/km",
                "147 bpm",
                "GAP 6:15",
                "L46",
                "✗ missed",
                "no run",
                "not run yet",
                "Week 49",
                "Time",
                "Load",
            ] {
                assert!(plain.contains(needle), "{width}: missing {needle}\n{plain}");
            }
            let run = plain.lines().position(|l| l.contains("7.5 km")).unwrap();
            let plan = plain.lines().position(|l| l.contains("6.7 km")).unwrap();
            assert_eq!(plan, run + 7, "{width}");
            let lines: Vec<Vec<char>> = plain.lines().map(|l| l.chars().collect()).collect();
            let head = lines
                .iter()
                .position(|l| l.windows(2).any(|w| w == ['▶', 'W']))
                .unwrap();
            let x = lines[head].iter().position(|&c| c == '▶').unwrap();
            let bar: Vec<_> = lines.iter().map(|l| l[x - 1] == '┃').collect();
            let card = usize::from(CARD_HEIGHT);
            assert!(
                bar[head..head + card].iter().all(|&b| b),
                "{width}
{plain}"
            );
            assert_eq!(
                bar.iter().filter(|&&b| b).count(),
                card,
                "{width}
{plain}"
            );
            assert!(
                plain.lines().all(|l| l.ends_with(['│', '╮', '╯'])),
                "{width}\n{plain}"
            );
            if std::env::var_os("INTERVALS_PREVIEW").is_some() {
                println!("{width} columns\n{plain}");
            }
        }
    }

    #[test]
    fn selected_day_is_tinted_in_both_layouts() {
        let report = week();
        for cards in [false, true] {
            let area = Rect::new(0, 0, 85, height(&report, 85, cards, 1));
            let mut buf = Buffer::empty(area);
            render(&report, area, &mut buf, Some(9.into()), cards);
            let plain = text(&buf, false);
            let head = plain.lines().position(|l| l.contains("▶Wed 02")).unwrap() as u16;
            let tinted: Vec<u16> = (0..area.height)
                .filter(|&y| (0..area.width).any(|x| buf[(x, y)].bg == TINT))
                .collect();
            assert!(tinted.contains(&head), "cards: {cards}");
            assert!(!tinted.contains(&(head - 1)), "cards: {cards}");
            let line = plain.lines().nth(usize::from(head)).unwrap();
            let x = line.chars().position(|c| c == '▶').unwrap() as u16;
            assert_eq!(buf[(x, head)].fg, ACCENT, "cards: {cards}");
        }
    }

    #[test]
    fn every_workout_of_a_day_can_be_picked() {
        let mut report = week();
        let easy = &mut report.calendar[11].plans;
        let copy = easy[0].clone();
        easy.push(copy);
        for (cards, pair) in [(false, 0), (false, 1), (true, 0), (true, 1)] {
            let area = Rect::new(0, 0, 85, height(&report, 85, cards, 1));
            let mut buf = Buffer::empty(area);
            let pick = Pick {
                day: 11,
                pair,
                span: None,
                marks: None,
            };
            render(&report, area, &mut buf, Some(pick), cards);
            let plain = text(&buf, false);
            let rows: Vec<&str> = plain.lines().collect();
            let day = rows.iter().position(|l| l.contains("Fri 04")).unwrap();
            if cards {
                assert!(plain.contains(&format!(" {}/2 ", pair + 1)), "{plain}");
                assert!(plain.contains("Easy 45m ×2"), "{plain}");
                continue;
            }
            assert!(rows[day].contains("Easy 45m ×2") && rows[day + 1].contains("Easy 45m ×2"));
            let tinted: Vec<usize> = (0..rows.len())
                .filter(|&y| buf[(2, y as u16)].bg == TINT)
                .collect();
            assert_eq!(tinted, [day + pair], "{plain}");
            assert!(rows[day + pair].contains('▶'), "{plain}");
        }
    }

    #[test]
    fn profile_scales_height_by_zone() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 4, 2));
        let area = buf.area;
        profile(&mut buf, area, &[(30.0, 1), (60.0, 4), (30.0, 1)]);
        let top: String = (0..4).map(|x| buf[(x, 0)].symbol().to_string()).collect();
        let bottom: String = (0..4).map(|x| buf[(x, 1)].symbol().to_string()).collect();
        assert_eq!(bottom, "▄██▄");
        assert_eq!(top, " ▄▄ ");
        assert_eq!(buf[(1, 1)].fg, ZONES[3]);
    }

    #[test]
    fn profile_keeps_short_recoveries_between_reps() {
        // The 4x5 min session from 12-03: 90 s recoveries in a 17-column card.
        let laps = [
            (661.0, 2),
            (299.0, 3),
            (90.0, 1),
            (300.0, 4),
            (90.0, 1),
            (300.0, 4),
            (90.0, 1),
            (300.0, 4),
            (90.0, 1),
            (510.0, 2),
        ];
        let columns = spread(&laps, 17);
        assert_eq!(columns.len(), 17);
        let digits: String = columns.iter().map(u8::to_string).collect();
        assert_eq!(digits, "22233144144144122");
        assert_eq!(spread(&laps, 6).len(), 6);
        assert_eq!(spread(&[(60.0, 2), (60.0, 2)], 3), [2, 2, 2]);
    }

    #[test]
    fn narrow_profile_folds_wobbles_before_walks() {
        // 11-26: 13 detected laps, including an 8 s start and a 52 s standstill at the end.
        let laps = [
            (8.0, 1),
            (545.0, 2),
            (125.0, 3),
            (285.0, 4),
            (94.0, 1),
            (303.0, 4),
            (27.0, 1),
            (299.0, 5),
            (50.0, 1),
            (342.0, 4),
            (62.0, 1),
            (396.0, 2),
            (52.0, 1),
        ];
        let digits = |width| -> String { spread(&laps, width).iter().map(u8::to_string).collect() };
        assert_eq!(digits(11), "23414151412");
        assert_eq!(digits(12), "234141514121");
        assert_eq!(digits(7), "2414142", "walks are the last to go");
    }
}
