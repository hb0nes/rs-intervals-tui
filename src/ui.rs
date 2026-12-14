use std::{
    fmt::Write as _,
    io::{self, Write as _},
};

use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style, Stylize},
    text::{Line, Span},
    widgets::{Bar, BarChart, BarGroup, Block, BorderType, Cell, Paragraph, Row, Table, Widget},
};

use crate::{
    data::{Report, Totals},
    days::Pick,
    settings::Settings,
};

pub(crate) fn badge(label: &str, role: Color) -> Span<'static> {
    Span::styled(
        format!(" {label} "),
        Style::new().bg(role).fg(Color::Black).bold(),
    )
}

const TABLE: u16 = 85;
pub(crate) const ACTUAL: Color = Color::LightCyan;
pub(crate) const PLAN: Color = Color::LightBlue;
pub(crate) const FATIGUE: Color = Color::LightMagenta;
pub(crate) const MUTED: Color = Color::Indexed(250);
pub(crate) const EDGE: Color = Color::Indexed(242);
pub(crate) const EASY: Color = Color::LightGreen;
pub(crate) const HARD: Color = Color::LightRed;
pub(crate) const ORANGE: Color = Color::Indexed(208);
/// Selection and focus: the focused panel, the selected week and day, the cursor.
pub(crate) const ACCENT: Color = Color::Indexed(177);
/// Background tint behind the selected week row and the selected day.
pub(crate) const TINT: Color = Color::Rgb(48, 30, 60);
/// Recessed series colours for weeks outside the selected one.
pub(crate) const ACTUAL_DIM: Color = Color::Indexed(30);
pub(crate) const PLAN_DIM: Color = Color::Indexed(61);
pub(crate) const FATIGUE_DIM: Color = Color::Indexed(96);
pub(crate) const FORM_DIM: Color = Color::Indexed(245);
/// Pace and HR zones 1–7, cool to hot.
pub(crate) const ZONES: [Color; 7] = [
    Color::Indexed(73),
    EASY,
    Color::LightYellow,
    ORANGE,
    HARD,
    FATIGUE,
    Color::Indexed(165),
];

pub(crate) fn panel(title: &str) -> Block<'_> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(EDGE))
        .title(Line::from(format!(" {title} ")).style(Style::new().bold()))
}

fn week_label(week: &crate::data::Week) -> String {
    week.start.format("%m-%d").to_string()
}

fn pair(actual: &Totals, plan: &Totals, field: impl Fn(&Totals) -> f64) -> String {
    let show = |total: &Totals| {
        if total.count == 0 {
            "–".into()
        } else {
            format!("{:.0}", field(total))
        }
    };
    format!("{}/{}", show(actual), show(plan))
}

fn share_color(value: f64) -> Color {
    match (value - 75.0).abs() {
        d if d <= 3.0 => EASY,
        d if d <= 6.0 => ORANGE,
        _ => HARD,
    }
}

pub(crate) fn form_zone(value: f64) -> (&'static str, Color) {
    match value {
        f if f > 20.0 => ("Transition", Color::LightYellow),
        f if f > 5.0 => ("Fresh", Color::LightCyan),
        f if f >= -10.0 => ("Grey zone", MUTED),
        f if f >= -30.0 => ("Optimal", EASY),
        _ => ("High risk", HARD),
    }
}

/// A whole number with its sign; a hair below zero is +0.
pub(crate) fn signed(value: f64) -> String {
    format!("{:+.0}", value.round() + 0.0)
}

fn split(total: &Totals) -> Span<'static> {
    total.easy_share().map_or(Span::raw("–"), |easy| {
        let rounded = easy.round() as u8;
        Span::styled(format!("{rounded}%/{}%", 100 - rounded), share_color(easy))
    })
}

fn row_height(width: u16) -> u16 {
    if width >= TABLE {
        1
    } else if width >= 48 {
        3
    } else {
        4
    }
}

pub fn week_row(width: u16, week: usize) -> u16 {
    1 + u16::from(width >= TABLE) + week as u16 * row_height(width)
}

fn overview(report: &Report, area: Rect, buf: &mut Buffer, pick: Option<Pick>) {
    let block = panel("Weekly overview");
    let inner = block.inner(area);
    block.render(area, buf);
    let compact = area.width < TABLE;
    // A `+` behind the load needs room, which the plan's shares have to spare.
    let partial = u16::from(report.weeks.iter().any(|w| w.plan.partial));
    let widths = [7, 7 + partial, 6, 7, 7, 9, 9 - partial, 8, 15].map(Constraint::Length);
    let rows = report.weeks.iter().enumerate().map(|(i, week)| {
        let actual = &week.actual;
        let plan = &week.plan;
        let actual_split = split(actual);
        let plan_split = split(plan);
        let (fit, form) = week.form.map_or(("–".into(), Span::raw("–")), |c| {
            let (name, color) = form_zone(c.form());
            let projected = if c.projected { "~" } else { "" };
            (
                format!("{projected}{:.0}/{:.0}", c.fitness, c.fatigue),
                Span::styled(format!("{projected}{} {name}", signed(c.form())), color),
            )
        });
        let selected = pick.is_some_and(|p| p.day / 7 == i);
        let spanned = pick.is_some_and(|p| p.spans(7 * i));
        let label = format!(
            "{}{}",
            if selected {
                "▶"
            } else if Some(i) == report.current {
                "›"
            } else {
                " "
            },
            week_label(week)
        );
        // Unsent changes: `~`, where a space stands otherwise.
        let label = label + if week.drafted { "~" } else { " " };
        let load = pair(actual, plan, |t| t.load) + if plan.partial { "+" } else { "" };
        let km = pair(actual, plan, |t| t.km);
        let easy = pair(actual, plan, |t| t.easy);
        let hard = pair(actual, plan, |t| t.hard);
        let row = if compact {
            let intensity = [
                Span::styled(format!("easy {easy}  "), EASY),
                Span::styled(format!("hard {hard}"), HARD),
            ];
            let shares = Line::from(vec![
                Span::raw("Act "),
                actual_split,
                Span::raw("  Plan "),
                plan_split,
            ]);
            let lines = if row_height(area.width) == 3 {
                vec![
                    Line::raw(format!("{label} load {load}  km {km}  fit/fat {fit}")),
                    Line::from([intensity.to_vec(), vec![Span::raw("  "), form]].concat()),
                    shares,
                ]
            } else {
                vec![
                    Line::raw(format!("{label}L {load}  km {km}")),
                    Line::from(intensity.to_vec()),
                    shares,
                    Line::from(vec![Span::raw(format!("F/F {fit}  ")), form]),
                ]
            };
            Row::new([Cell::from(lines)]).height(row_height(area.width))
        } else {
            Row::new([
                Cell::new(label),
                Cell::new(load),
                Cell::new(km),
                Cell::new(easy).fg(EASY),
                Cell::new(hard).fg(HARD),
                Cell::new(actual_split),
                Cell::new(plan_split),
                Cell::new(fit),
                Cell::new(form),
            ])
        };
        if selected {
            row.style(Style::new().fg(ACCENT).bg(TINT).bold())
        } else if spanned {
            row.style(Style::new().bg(TINT))
        } else if Some(i) == report.current {
            row.style(Style::new().fg(ACTUAL).bold())
        } else {
            row
        }
    });
    let table_height = (report.weeks.len() as u16) * row_height(area.width) + u16::from(!compact);
    let [body, note] =
        Layout::vertical([Constraint::Length(table_height), Constraint::Min(0)]).areas(inner);
    if compact {
        Table::new(rows, [Constraint::Fill(1)]).render(body, buf);
    } else {
        Table::new(rows, widths)
            .column_spacing(1)
            .header(
                Row::new([
                    " Week", "Load", "Km", "Easy m", "Hard m", "Act E/H", "Plan E/H", "Fit/Fat",
                    "Form",
                ])
                .style(Style::new().fg(MUTED).bold()),
            )
            .render(body, buf);
    }
    let notes = [
        Line::raw("Load, km, minutes: actual/plan. E/H: easy/hard of zoned minutes."),
        Line::from(vec![
            Span::raw("75%/25% target: "),
            Span::styled("≤3 pp", EASY),
            Span::raw(" / "),
            Span::styled("3–6 pp", ORANGE),
            Span::raw(" / "),
            Span::styled(">6 pp", HARD),
        ]),
        Line::raw("Fit/Fat, Form: last sample of week · ~ projected"),
    ];
    let offset = u16::from(note.height > notes.len() as u16);
    Paragraph::new(notes.to_vec())
        .style(Style::new().fg(MUTED))
        .wrap(ratatui::widgets::Wrap { trim: true })
        .render(
            Rect::new(
                note.x + 1,
                note.y + offset,
                note.width.saturating_sub(2),
                note.height - offset,
            ),
            buf,
        );
}

const VOLUME_GUTTER: u16 = 6;

fn weeks_per_plot(width: u16) -> usize {
    usize::from((width - VOLUME_GUTTER - 2) / 2)
}

fn bar_rows(ticks: u16) -> u16 {
    9_u16.div_ceil(ticks) * ticks
}

fn volume_height(report: &Report, width: u16, km: bool) -> u16 {
    let (_, ticks) = volume_scale(report, km);
    let plots = report.weeks.len().div_ceil(weeks_per_plot(width)) as u16;
    (bar_rows(ticks) + 3) * plots + 2
}

fn volume_scale(report: &Report, km: bool) -> (u16, u16) {
    let peak = report
        .weeks
        .iter()
        .flat_map(|w| [&w.actual, &w.plan])
        .map(|t| if km { t.km } else { t.hours })
        .fold(0.0, f64::max);
    let step = if !km {
        1
    } else if peak <= 30.0 {
        5
    } else {
        10
    };
    (
        step,
        (peak / f64::from(step)).ceil().clamp(1.0, 180.0) as u16,
    )
}

fn volume(
    report: &Report,
    area: Rect,
    buf: &mut Buffer,
    title: &str,
    unit: &str,
    metric: impl Fn(&Totals) -> f64,
    day: Option<usize>,
) {
    let (step, ticks) = volume_scale(report, unit == "km");
    let legend = Line::from(vec![
        Span::styled(" █ Act", ACTUAL),
        Span::raw("/"),
        Span::styled("▓ Plan ", PLAN),
    ])
    .right_aligned();
    let block = panel(title).title(legend);
    let mut inner = block.inner(area);
    block.render(area, buf);
    if let Some(i) = day.map(|d| d / 7) {
        let week = &report.weeks[i];
        let value = |t: &Totals| {
            if t.count == 0 {
                "–".into()
            } else {
                format!("{:.3} {unit}", metric(t))
            }
        };
        let line = Line::from(vec![
            Span::styled("◆ ", ACCENT),
            Span::styled(format!("{}  ", week_label(week)), ACTUAL),
            Span::styled(format!("A {}", value(&week.actual)), ACTUAL),
            Span::styled(format!("  P {}", value(&week.plan)), PLAN),
        ]);
        Paragraph::new(line).render(Rect { height: 1, ..inner }, buf);
        inner.y += 1;
        inner.height -= 1;
    }
    if !report
        .weeks
        .iter()
        .any(|w| metric(&w.actual) > 0.0 || metric(&w.plan) > 0.0)
    {
        Paragraph::new("No runs in this window")
            .centered()
            .fg(MUTED)
            .render(inner, buf);
        return;
    }
    let capacity = weeks_per_plot(area.width);
    let plots = report.weeks.len().div_ceil(capacity) as u16;
    let stride = inner.height / plots;
    for (i, weeks) in report.weeks.chunks(capacity).enumerate() {
        let current = day
            .map(|d| d / 7)
            .or(report.current)
            .and_then(|current| current.checked_sub(i * capacity));
        let part = Rect::new(inner.x, inner.y + i as u16 * stride, inner.width, stride);
        let mark = (current, day.is_some());
        volume_plot(weeks, mark, part, buf, (step, ticks), unit, &metric);
    }
}

/// `current` is marked on the axis; when it is a selection it is bracketed and other weeks recede.
fn volume_plot(
    weeks: &[crate::data::Week],
    (current, chosen): (Option<usize>, bool),
    area: Rect,
    buf: &mut Buffer,
    (step, ticks): (u16, u16),
    unit: &str,
    metric: impl Fn(&Totals) -> f64,
) {
    let max = u32::from(step) * u32::from(ticks);
    let [axis, plot] =
        Layout::horizontal([Constraint::Length(VOLUME_GUTTER), Constraint::Min(0)]).areas(area);
    let count = weeks.len() as u16;
    let values_fit = plot.width / count >= 8;
    let stagger = plot.width / count < 3;
    let bar_height = ((plot.height - 3) / ticks) * ticks;
    for i in 0..=ticks {
        let y = plot.y + i * bar_height / ticks;
        let value = u32::from(step) * u32::from(ticks - i);
        Paragraph::new(format!("{value:>4} ┤"))
            .fg(MUTED)
            .render(Rect::new(axis.x, y, axis.width, 1), buf);
    }
    for x in plot.x..plot.right() {
        buf[(x, plot.y + bar_height)].set_symbol("─").set_fg(EDGE);
    }
    for (i, week) in weeks.iter().enumerate() {
        let i = i as u16;
        let left = plot.width * i / count;
        let size = plot.width * (i + 1) / count - left;
        let x = plot.x + left;
        let label = if plot.width / count >= 6 {
            week_label(week)
        } else {
            week.start.format("%d").to_string()
        };
        let selected = Some(i as usize) == current;
        let (act, pln) = if chosen && !selected {
            (ACTUAL_DIM, PLAN_DIM)
        } else {
            (ACTUAL, PLAN)
        };
        if selected && chosen {
            for x in x + u16::from(size > 2)..x + size - u16::from(size > 2) {
                buf[(x, plot.y + bar_height)].set_symbol("━").set_fg(ACCENT);
            }
        }
        let style = if selected {
            buf[(x + size / 2, plot.y + bar_height)]
                .set_symbol("◆")
                .set_fg(if chosen { ACCENT } else { ACTUAL });
            Style::new().fg(if chosen { ACCENT } else { ACTUAL }).bold()
        } else {
            Style::new().fg(MUTED)
        };
        Paragraph::new(label).centered().style(style).render(
            Rect::new(
                x,
                plot.y + bar_height + 1 + if stagger { i % 2 } else { 0 },
                size,
                1,
            ),
            buf,
        );
        let [actual, plan] = [&week.actual, &week.plan].map(&metric);
        if values_fit {
            let fmt = |total: &Totals, value: f64| {
                if total.count == 0 {
                    "–".to_string()
                } else if unit == "h" {
                    format!("{value:.1}")
                } else {
                    format!("{value:.0}")
                }
            };
            let values = Line::from(vec![
                Span::styled(fmt(&week.actual, actual), act),
                Span::raw("/"),
                Span::styled(fmt(&week.plan, plan), pln),
            ]);
            Paragraph::new(values)
                .centered()
                .render(Rect::new(x, plot.bottom() - 1, size, 1), buf);
        }
        let gap = u16::from(size >= 3);
        let bar = ((size - gap) / 2).min(match size {
            0..=6 => 1,
            7..=8 => 2,
            _ => 3,
        });
        if bar == 0 {
            continue;
        }
        let width = 2 * bar + gap;
        let x = x + (size - width) / 2;
        for (x, value, color, planned) in
            [(x, actual, act, false), (x + bar + gap, plan, pln, true)]
        {
            let mut glyphs = ratatui::symbols::bar::NINE_LEVELS;
            if planned {
                glyphs.full = "▓";
            }
            BarChart::default()
                .bar_width(bar)
                .bar_set(glyphs)
                .max(u64::from(max) * 100)
                .data(
                    BarGroup::default().bars(&[Bar::default()
                        .value((value * 100.0).round() as u64)
                        .style(color)
                        .text_value("")]),
                )
                .render(Rect::new(x, plot.y, bar, bar_height), buf);
        }
    }
}

pub fn render(report: &Report, width: u16, settings: &Settings) -> Buffer {
    dashboard(report, width, None, settings).0
}

pub fn dashboard(
    report: &Report,
    width: u16,
    pick: Option<Pick>,
    settings: &Settings,
) -> (Buffer, [Rect; 6]) {
    let weeks = report.weeks.len() as u16;
    let wide = width >= TABLE + 2 + (weeks * 3 + 5).max(41);
    let left = weeks * row_height(width) + if width < 48 { 10 } else { 7 };
    let days = crate::days::height(
        report,
        if wide { TABLE } else { width },
        settings.cards,
        pick.map(|p| p.day / 7).or(report.current).unwrap_or(0),
    );
    let charts_width = if wide { width - TABLE - 2 } else { width };
    let distance_height = volume_height(report, charts_width, true) + u16::from(pick.is_some());
    let time_height = volume_height(report, charts_width, false) + u16::from(pick.is_some());
    let right = distance_height + time_height + 14 + 17;
    let root = Rect::new(
        0,
        0,
        width,
        1 + if wide {
            (left + days).max(right)
        } else {
            left + days + right
        },
    );
    let mut buf = Buffer::empty(root);
    let [title, body] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(root);
    Paragraph::new(Line::from(vec![
        Span::styled(" INTERVALS.ICU ", Style::new().fg(ACTUAL).bold()),
        Span::styled("/ RUN TRAINING", MUTED),
    ]))
    .render(title, &mut buf);
    let (table, charts) = if wide {
        let [table, _, charts] = Layout::horizontal([
            Constraint::Length(TABLE),
            Constraint::Length(2),
            Constraint::Min(0),
        ])
        .areas(body);
        (table, charts)
    } else {
        let [table, charts] =
            Layout::vertical([Constraint::Length(left + days), Constraint::Min(0)]).areas(body);
        (table, charts)
    };
    let table = Rect {
        height: left,
        ..table
    };
    let days = Rect {
        y: table.bottom(),
        height: days,
        ..table
    };
    let [distance, time, fitness, form] = Layout::vertical([
        Constraint::Length(distance_height),
        Constraint::Length(time_height),
        Constraint::Length(14),
        Constraint::Length(17),
    ])
    .areas(charts);
    let panels = [table, days, distance, time, fitness, form];
    for (i, &area) in panels.iter().enumerate() {
        draw_panel(report, i, area, &mut buf, pick, settings);
    }
    (buf, panels)
}

pub const DAYS: usize = 1;

pub const PANEL_NAMES: [&str; 6] = [
    "Weekly overview",
    "Days",
    "Distance",
    "Moving time",
    "Fitness & fatigue",
    "Form",
];

fn draw_panel(
    report: &Report,
    panel: usize,
    area: Rect,
    buf: &mut Buffer,
    pick: Option<Pick>,
    settings: &Settings,
) {
    let graph = settings.graph;
    let day = pick.map(|p| p.day);
    match panel {
        0 => overview(report, area, buf, pick),
        DAYS => crate::days::render(report, area, buf, pick, settings.cards),
        2 => volume(report, area, buf, "Distance · km", "km", |t| t.km, day),
        3 => volume(report, area, buf, "Moving time · h", "h", |t| t.hours, day),
        4 => crate::daily::render(report, area, buf, crate::daily::Metric::Load, day, graph),
        _ => crate::daily::render(report, area, buf, crate::daily::Metric::Form, day, graph),
    }
}

pub fn zoom(
    report: &Report,
    panel: usize,
    (width, height): (u16, u16),
    day: usize,
    settings: &Settings,
) -> Buffer {
    let minimum = match panel {
        0 => report.weeks.len() as u16 * row_height(width) + if width < 48 { 10 } else { 7 },
        DAYS => crate::days::height(report, width, settings.cards, day / 7),
        2 | 3 => volume_height(report, width, panel == 2) + 1,
        4 => 14,
        _ => 17,
    };
    let area = Rect::new(
        0,
        0,
        width,
        if panel <= DAYS {
            minimum
        } else {
            minimum.max(height)
        },
    );
    let mut buf = Buffer::empty(area);
    draw_panel(report, panel, area, &mut buf, Some(day.into()), settings);
    buf
}

fn sgr(color: Color, background: bool) -> String {
    let base = if background { 40 } else { 30 };
    match color {
        Color::LightRed => (base + 61).to_string(),
        Color::LightGreen => (base + 62).to_string(),
        Color::LightBlue => (base + 64).to_string(),
        Color::LightMagenta => (base + 65).to_string(),
        Color::LightYellow => (base + 63).to_string(),
        Color::LightCyan => (base + 66).to_string(),
        Color::White => (base + 67).to_string(),
        Color::Indexed(i) => format!("{};5;{i}", base + 8),
        Color::Rgb(r, g, b) => format!("{};2;{r};{g};{b}", base + 8),
        _ => (base + 9).to_string(),
    }
}

pub fn text(buf: &Buffer, color: bool) -> String {
    let mut out = String::new();
    for row in buf.content.chunks(buf.area.width as usize) {
        let end = row
            .iter()
            .rposition(|c| c.symbol() != " " || (color && c.bg != Color::Reset))
            .map_or(0, |i| i + 1);
        let mut style = (Color::Reset, Color::Reset, Modifier::empty());
        for cell in &row[..end] {
            let next = (cell.fg, cell.bg, cell.modifier);
            if color && style != next {
                let bold = if next.2.contains(Modifier::BOLD) {
                    ";1"
                } else {
                    ""
                };
                let _ = write!(
                    out,
                    "\x1b[0;{};{}{bold}m",
                    sgr(next.0, false),
                    sgr(next.1, true)
                );
                style = next;
            }
            out.push_str(cell.symbol());
        }
        if color && style != (Color::Reset, Color::Reset, Modifier::empty()) {
            out.push_str("\x1b[0m");
        }
        out.push('\n');
    }
    out
}

fn themed(report: &Report, width: u16, settings: &Settings) -> Buffer {
    let mut buf = render(report, width, settings);
    settings.theme.apply(&mut buf);
    buf
}

pub fn print(report: &Report, width: u16, color: bool, settings: &Settings) -> io::Result<()> {
    io::stdout()
        .lock()
        .write_all(text(&themed(report, width, settings), color).as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::Condition;
    use chrono::NaiveDate;

    fn sample() -> Report {
        let mut report = Report::empty(NaiveDate::from_ymd_opt(2026, 12, 3).unwrap(), 4);
        for (i, w) in report.weeks.iter_mut().enumerate() {
            let totals = |km, easy, hard| Totals {
                count: 5,
                load: km * 7.,
                km,
                hours: (easy + hard) / 60.,
                easy,
                hard,
                partial: false,
            };
            if i <= 4 {
                w.actual = totals([40., 46., 38., 44., 8.][i], 206. - i as f64 * 6., 66.);
            }
            if i <= 5 {
                w.plan = totals([15., 40., 44., 42., 43., 53.][i], 260., 60.);
            }
            if i < 6 {
                for d in 0..7 {
                    report.days[7 * i + d] = Some(Condition {
                        fitness: 25. + i as f64 * 2. + d as f64 * 0.2,
                        fatigue: 35. + ((i * 7 + d) as f64 * 0.6).sin() * 5. + i as f64 * 2.,
                        projected: i > 4 || i == 4 && d > 3,
                    });
                }
                w.form = report.days[7 * i + 6];
            }
        }
        report
    }

    #[test]
    fn renders_same_panels_and_current_week_in_each_layout() {
        for width in [32, 68, 80, 128, 160] {
            let buf = render(&sample(), width, &Settings::default());
            let plain = text(&buf, false);
            for title in [
                "Weekly overview",
                "Distance · km",
                "Moving time · h",
                "75%/25% target",
                "Form · fitness minus fatigue",
                "Today",
                "High risk",
                "Fitness & fatigue",
                "›11-30",
                "12-28",
                "~",
            ] {
                assert!(plain.contains(title), "{width}: missing {title}");
            }
            let wide = width >= 128;
            assert!(buf.area.height >= 60);
            assert_eq!(
                plain.lines().nth(1).unwrap().contains("Distance · km"),
                wide
            );
            assert!(
                plain
                    .lines()
                    .skip(1)
                    .all(|line| line.ends_with(['│', '╮', '╯']))
            );
            if width >= 68 {
                let (previous, last) = if width == 128 {
                    ("21", "28")
                } else {
                    ("12-21", "12-28")
                };
                assert_eq!(
                    plain
                        .lines()
                        .filter(|line| {
                            let line = line.trim_end_matches('│');
                            let mut labels = line.split_whitespace().rev();
                            labels.next() == Some(last) && labels.next() == Some(previous)
                        })
                        .count(),
                    2,
                    "{width}: both bar charts should show the last two weeks"
                );
            }
            assert!(!plain.contains('\x1b'));
            assert!(plain.contains("  60 ┤") && plain.contains("  50 ┤"));
            let distance = plain
                .split_once("Distance · km")
                .unwrap()
                .1
                .split_once("Moving time · h")
                .unwrap()
                .0;
            let time = plain
                .split_once("Moving time · h")
                .unwrap()
                .1
                .split_once("Fitness & fatigue")
                .unwrap()
                .0;
            for (chart, ticks) in [
                (distance, [60, 50, 40, 30, 20, 10, 0]),
                (time, [6, 5, 4, 3, 2, 1, 0]),
            ] {
                let rows: Vec<_> = ticks
                    .iter()
                    .map(|tick| {
                        chart
                            .lines()
                            .position(|line| line.contains(&format!("│{tick:>4} ┤")))
                            .unwrap()
                    })
                    .collect();
                assert!(rows.windows(2).all(|pair| pair[1] == pair[0] + 2));
            }
            assert!(plain.contains("~34/48"));
            for tick in 0..=6 {
                assert!(
                    plain.contains(&format!("   {tick} ┤")),
                    "missing hour tick {tick}"
                );
            }
            assert!(text(&buf, true).contains(";92;49m"));
            assert!(text(&buf, true).contains(";96;49;1m"));
            assert!(text(&buf, true).contains("\x1b[0;92;49m"));
            if std::env::var_os("INTERVALS_PREVIEW").is_some() {
                println!("{width} columns\n{plain}");
            }
        }
    }

    #[test]
    fn selected_week_links_exact_values_and_only_tints_the_selection() {
        let mut report = sample();
        report.weeks[4].actual.km = 8.123;
        report.days[30] = Some(Condition {
            fitness: 30.42,
            fatigue: 43.95,
            projected: false,
        });
        for width in [32, 80, 140] {
            let (buf, _) = dashboard(&report, width, Some(30.into()), &Settings::default());
            let view = text(&buf, false);
            for value in [
                "▶11-30",
                "A 8.123 km",
                "Fit 30.42",
                "Fat 43.95",
                "-13.53 Optimal",
            ] {
                assert!(view.contains(value), "{width} columns: missing {value}");
            }
            assert_eq!(view.matches("Fit 30.42").count(), 2);
            assert!(
                buf.content
                    .iter()
                    .all(|c| [Color::Reset, TINT].contains(&c.bg))
            );
            let tinted = |line: &str| {
                let y = view.lines().position(|l| l.contains(line)).unwrap() as u16;
                (0..buf.area.width).any(|x| buf[(x, y)].bg == TINT)
            };
            assert!(tinted("▶11-30") && !tinted("11-23"), "{width} columns");
        }
    }

    #[test]
    fn selected_week_stays_lit_and_bracketed_while_other_weeks_recede() {
        let report = sample();
        let dim = [ACTUAL_DIM, PLAN_DIM, FATIGUE_DIM, FORM_DIM];
        let (buf, panels) = dashboard(&report, 140, Some(23.into()), &Settings::default());
        let cells = |area: Rect| {
            let buf = &buf;
            (area.y..area.bottom())
                .flat_map(move |y| (area.x..area.right()).map(move |x| &buf[(x, y)]))
        };
        for &chart in &panels[2..] {
            assert!(cells(chart).any(|c| c.symbol() == "━" && c.fg == ACCENT));
            assert!(cells(chart).any(|c| dim.contains(&c.fg)));
        }
        let bars = |color| {
            cells(panels[2])
                .filter(|c| c.symbol() == "█" && c.fg == color)
                .count()
        };
        assert!(bars(ACTUAL) > 0 && bars(ACTUAL_DIM) > bars(ACTUAL));

        let unselected = render(&report, 140, &Settings::default());
        assert!(unselected.content.iter().all(|c| !dim.contains(&c.fg)));
        assert!(!text(&unselected, false).contains('━'));
    }

    #[test]
    fn handles_empty_window_and_threshold_edges() {
        let plain = text(
            &render(
                &Report::empty(NaiveDate::from_ymd_opt(2026, 12, 3).unwrap(), 0),
                128,
                &Settings::default(),
            ),
            false,
        );
        assert_eq!(plain.matches("No runs in this window").count(), 2);
        assert!(plain.contains("No fitness data in this window"));
        assert_eq!(
            [72., 78., 69., 81., 68., 82.].map(share_color),
            [EASY, EASY, ORANGE, ORANGE, HARD, HARD]
        );
        assert_eq!(form_zone(-30.).0, "Optimal");
        assert_eq!(form_zone(-30.1).0, "High risk");
    }
}
