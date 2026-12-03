use chrono::Days;
use ratatui::{
    buffer::Buffer,
    layout::{Alignment, Rect},
    style::{Color, Style, Stylize},
    symbols::Marker,
    text::{Line, Span},
    widgets::{Axis, Chart, Dataset, GraphType, Paragraph, Widget},
};

use crate::{
    data::{Condition, Report},
    graph::{self, Trace},
    ui::{
        ACCENT, ACTUAL, ACTUAL_DIM, EDGE, FATIGUE, FATIGUE_DIM, FORM_DIM, MUTED, form_zone, panel,
    },
};

#[derive(Clone, Copy)]
pub enum Metric {
    Load,
    Form,
}

/// Points of one series in one colour.
type Stroke = (Vec<(f64, f64)>, Color);

struct Series {
    values: Vec<Option<(f64, bool)>>,
    color: Color,
    dim: Color,
}

pub fn render(
    report: &Report,
    area: Rect,
    buf: &mut Buffer,
    metric: Metric,
    selected: Option<usize>,
    style: graph::Style,
) {
    let is_form = matches!(metric, Metric::Form);
    let block = panel(if is_form {
        "Form · fitness minus fatigue"
    } else {
        "Fitness & fatigue"
    });
    let inner = block.inner(area);
    block.render(area, buf);
    if let Some(i) = selected {
        let mut lines = vec![Line::styled(
            format!("◆ {}  No data", date_label(report, i)),
            MUTED,
        )];
        if let Some(point) = report.days[i] {
            let (zone, color) = form_zone(point.form());
            let plan = if point.projected { " (plan)" } else { "" };
            lines = vec![
                Line::from(vec![
                    Span::raw(format!("◆ {}{plan} ", date_label(report, i))),
                    Span::styled(format!("{:+.2} {zone}", point.form()), color),
                ]),
                Line::from(vec![
                    Span::styled(format!("Fit {:.2}  ", point.fitness), ACTUAL),
                    Span::styled(format!("Fat {:.2}", point.fatigue), FATIGUE),
                ]),
            ];
        }
        if report.days.iter().any(Option::is_some) {
            plot(report, inner, buf, metric, lines, selected, style);
        } else {
            Paragraph::new(lines).render(inner, buf);
        }
        return;
    }
    let Some((i, current)) = report
        .days
        .iter()
        .enumerate()
        .rev()
        .find_map(|(i, point)| point.filter(|p| !p.projected).map(|p| (i, p)))
    else {
        if report.days.iter().all(Option::is_none) {
            Paragraph::new(if is_form {
                "No form data in this window"
            } else {
                "No fitness data in this window"
            })
            .fg(MUTED)
            .centered()
            .render(inner, buf);
            return;
        }
        plot(report, inner, buf, metric, Vec::new(), None, style);
        return;
    };
    let date = if Some(i) == report.today_index {
        "Today".into()
    } else {
        date_label(report, i)
    };
    let summary = if is_form {
        let (zone, color) = form_zone(current.form());
        vec![
            Span::styled(format!("{date} "), MUTED),
            Span::styled(
                format!("{:+.0} {zone}", current.form()),
                Style::new().fg(color).bold(),
            ),
        ]
    } else {
        vec![
            Span::styled(format!("{date}  "), MUTED),
            Span::styled(format!("Fitness {:.0}", current.fitness), ACTUAL),
            Span::styled(format!("  Fatigue {:.0}", current.fatigue), FATIGUE),
        ]
    };
    plot(
        report,
        inner,
        buf,
        metric,
        vec![Line::from(summary)],
        None,
        style,
    );
}

fn date_label(report: &Report, day: usize) -> String {
    (report.weeks[0].start + Days::new(day as u64))
        .format("%m-%d")
        .to_string()
}

fn plot(
    report: &Report,
    area: Rect,
    buf: &mut Buffer,
    metric: Metric,
    summary: Vec<Line<'_>>,
    selected: Option<usize>,
    style: graph::Style,
) {
    let is_form = matches!(metric, Metric::Form);
    let summary_height = (summary.len() as u16).max(1);
    Paragraph::new(summary).render(
        Rect {
            height: summary_height,
            ..area
        },
        buf,
    );
    let make = |get: fn(Condition) -> f64, color, dim| Series {
        values: report
            .days
            .iter()
            .map(|day| day.map(|p| (get(p), p.projected)))
            .collect(),
        color,
        dim,
    };
    let series = if is_form {
        vec![make(Condition::form, Color::White, FORM_DIM)]
    } else {
        vec![
            make(|p| p.fitness, ACTUAL, ACTUAL_DIM),
            make(|p| p.fatigue, FATIGUE, FATIGUE_DIM),
        ]
    };
    // Days outside the selected week recede.
    let week = selected.map(|i| i / 7 * 7..(i / 7 * 7 + 7).min(report.days.len()));
    let inside = |i: usize| week.as_ref().is_none_or(|w| w.contains(&i));
    let [lo, hi] = bounds(&series, is_form);
    let width = 5;
    let graph = Rect::new(
        area.x + width,
        area.y + summary_height,
        area.width - width,
        area.height - summary_height - if is_form { 4 } else { 3 },
    );
    let day_max = (report.days.len() - 1) as f64;
    let cursor = selected.or(report.today_index);
    let marker = cursor.map(|i| [(i as f64, lo), (i as f64, hi)]);
    let chart = |datasets: Vec<Dataset<'_>>, buf: &mut Buffer| {
        Chart::new(datasets)
            .x_axis(Axis::default().bounds([0., day_max]))
            .y_axis(Axis::default().bounds([lo, hi]))
            .legend_position(None)
            .render(graph, buf);
    };
    if let Some(marker) = &marker {
        chart(
            vec![
                Dataset::default()
                    .graph_type(GraphType::Line)
                    .marker(Marker::Custom(if selected.is_some() {
                        '│'
                    } else {
                        '┊'
                    }))
                    .style(if selected.is_some() { ACCENT } else { EDGE })
                    .data(marker),
            ],
            buf,
        );
    }
    // Per series, dim traces come first so the selected week's colour wins where they meet.
    let mut lines: Vec<Vec<Stroke>> = Vec::new();
    let mut dots: Vec<Stroke> = Vec::new();
    for s in &series {
        let mut traces: [Vec<Vec<(f64, f64)>>; 2] = Default::default();
        let mut line = Vec::new();
        let mut bright = true;
        let mut projected = [Vec::new(), Vec::new()];
        for (i, v) in s.values.iter().copied().enumerate() {
            match v {
                Some((y, false)) => {
                    let point = (i as f64, y);
                    let here = inside(i);
                    // The stroke across a week edge belongs to the dim side.
                    if !line.is_empty() && here != bright {
                        let last = *line.last().unwrap();
                        if here {
                            line.push(point);
                        }
                        traces[usize::from(bright)].push(std::mem::take(&mut line));
                        if !here {
                            line.push(last);
                        }
                    }
                    bright = here;
                    line.push(point);
                }
                gap => {
                    if !line.is_empty() {
                        traces[usize::from(bright)].push(std::mem::take(&mut line));
                    }
                    if let Some((y, true)) = gap {
                        projected[usize::from(inside(i))].push((i as f64, y));
                    }
                }
            }
        }
        if !line.is_empty() {
            traces[usize::from(bright)].push(line);
        }
        let [dim, lit] = traces;
        lines.push(
            dim.into_iter()
                .map(|t| (t, s.dim))
                .chain(lit.into_iter().map(|t| (t, s.color)))
                .collect(),
        );
        let [dim, lit] = projected;
        dots.extend([(dim, s.dim), (lit, s.color)]);
    }
    let traces: Vec<Vec<Trace>> = lines
        .iter()
        .map(|series| {
            series
                .iter()
                .map(|(points, color)| Trace {
                    points,
                    color: *color,
                })
                .collect()
        })
        .collect();
    crate::graph::draw(buf, graph, style, [0., day_max], [lo, hi], &traces);
    let selected_points: Vec<_> = selected
        .into_iter()
        .flat_map(|i| {
            series
                .iter()
                .filter_map(move |s| s.values[i].map(|(y, _)| ([(i as f64, y)], s.color)))
        })
        .collect();
    let overlay = dots
        .iter()
        .filter(|(points, _)| !points.is_empty())
        .map(|(points, color)| {
            Dataset::default()
                .marker(Marker::Dot)
                .graph_type(GraphType::Scatter)
                .style(*color)
                .data(points)
        })
        .chain(selected_points.iter().map(|(point, color)| {
            Dataset::default()
                .marker(Marker::Custom('◆'))
                .style(*color)
                .data(point)
        }))
        .collect();
    chart(overlay, buf);

    let row = |value: f64| ((hi - value) / (hi - lo) * f64::from(graph.height - 1)).round() as u16;
    if is_form {
        for y in 0..graph.height {
            let value = hi - (hi - lo) * f64::from(y) / f64::from(graph.height - 1);
            let (_, color) = form_zone(value);
            buf[(graph.x - 1, graph.y + y)]
                .set_symbol("▐")
                .set_fg(color);
        }
    }
    let mut ticks = Vec::new();
    if is_form {
        ticks.extend([20., 5., -10., -30.]);
    } else {
        ticks.extend((0..=4).map(|i| lo + (hi - lo) * f64::from(i) / 4.));
    }
    for value in ticks {
        Paragraph::new(format!("{value:>3.0} {}", if is_form { "▐" } else { "┤" }))
            .fg(if is_form { form_zone(value).1 } else { MUTED })
            .render(Rect::new(area.x, graph.y + row(value), width, 1), buf);
    }
    let axis = Rect::new(graph.x, graph.bottom(), graph.width, 1);
    for x in axis.x..axis.right() {
        buf[(x, axis.y)].set_symbol("─").set_fg(EDGE);
    }
    let labels = Rect {
        y: axis.y + 1,
        ..axis
    };
    for (i, align) in [(0, Alignment::Left), (day_max as usize, Alignment::Right)] {
        Paragraph::new(date_label(report, i))
            .alignment(align)
            .fg(MUTED)
            .render(labels, buf);
    }
    let column =
        |day: usize| graph.x + (day as f64 / day_max * f64::from(graph.width - 1)).round() as u16;
    if let Some(week) = &week {
        for x in column(week.start)..=column(week.end - 1) {
            buf[(x, axis.y)].set_symbol("━").set_fg(ACCENT);
        }
    }
    if let Some(today) = cursor {
        let x = column(today);
        buf[(x, axis.y)]
            .set_symbol(if selected.is_some() { "◆" } else { "▲" })
            .set_fg(if selected.is_some() { ACCENT } else { MUTED });
        if x >= graph.x + 8 && x + 8 < graph.right() {
            Paragraph::new(date_label(report, today))
                .fg(MUTED)
                .render(Rect::new(x - 2, labels.y, 5, 1), buf);
        }
    }
    let foot = Rect::new(
        area.x,
        labels.y + 1,
        area.width,
        if is_form { 2 } else { 1 },
    );
    let zones = |values: &[f64]| {
        Line::from(
            values
                .iter()
                .flat_map(|&f| {
                    let (label, color) = form_zone(f);
                    [Span::styled(label, color), Span::raw("  ")]
                })
                .collect::<Vec<_>>(),
        )
    };
    let legend = if is_form {
        let mut lower = zones(&[-15., -31.]);
        lower.spans.push(Span::styled("• plan", MUTED));
        vec![zones(&[21., 6., 0.]), lower]
    } else {
        vec![Line::styled(
            if selected.is_some() {
                "• projected   ◆ selected"
            } else {
                "• projected   ▲ today"
            },
            MUTED,
        )]
    };
    Paragraph::new(legend).render(foot, buf);
}

fn bounds(series: &[Series], is_form: bool) -> [f64; 2] {
    let seed: (f64, f64) = if is_form {
        (-40., 30.)
    } else {
        (f64::INFINITY, f64::NEG_INFINITY)
    };
    let (lo, hi) = series
        .iter()
        .flat_map(|s| s.values.iter().flatten())
        .fold(seed, |(lo, hi), &(v, _)| (lo.min(v), hi.max(v)));
    let step = if is_form { 10. } else { 5. };
    let lo = (lo / step).floor() * step;
    let hi = ((hi / step).ceil() * step).max(lo + step * 2.);
    [lo, hi]
}
