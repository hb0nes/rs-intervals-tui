use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Rect},
    style::{Color, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, BorderType, Cell, Paragraph, Row, Table, Widget},
};

use crate::keys::labels::*;
use crate::{
    data::{Planned, Report, Run, Stats, Step, Streams, Zones},
    days::{DASHED, clock, pace, profile, status, zone_color},
    graph::{self, Trace},
    ui::{ACCENT, ACTUAL, EDGE, FATIGUE, HARD, MUTED, ORANGE, PLAN, TINT, panel},
};

pub enum Load {
    Pending,
    Ready(Streams),
    Failed(String),
}

#[derive(Clone, Default)]
pub struct Cursor {
    pub pins: crate::local::Pins,
    pub correcting: Option<usize>,
    pub levels: Vec<Level>,
    pub hide_targets: bool,
    pub at: usize,
    pub mark: Option<usize>,
    pub range: Option<(usize, usize)>,
    pub lap: Option<usize>,
}

#[derive(Clone)]
pub struct Level {
    pub range: (usize, usize),
    pub lap: Option<usize>,
    pub at: usize,
}

impl Cursor {
    pub fn zoom(&self) -> Option<(usize, usize)> {
        self.levels.last().map(|l| l.range)
    }
    pub fn zoom_in(&mut self, bounds: (usize, usize)) -> bool {
        let Some((a, b)) = self.range else {
            return false;
        };
        if a >= b || a < bounds.0 || b > bounds.1 || (a, b) == bounds {
            return false;
        }
        self.levels.push(Level {
            range: (a, b),
            lap: self.lap,
            at: self.at,
        });
        self.at = self.at.clamp(a, b);
        true
    }
    pub fn zoom_out(&mut self) {
        if let Some(level) = self.levels.pop() {
            self.mark = None;
            self.range = Some(level.range);
            self.lap = level.lap;
            self.at = level.at;
        }
    }

    /// The highlighted samples: a pending mark stretches to the cursor.
    pub fn span(&self) -> Option<(usize, usize)> {
        self.mark
            .map(|m| (m.min(self.at), m.max(self.at)))
            .or(self.range)
    }
}

/// What the key handler needs from the last frame.
#[derive(Clone, Default)]
pub struct Frame {
    pub assignments: Vec<Option<usize>>,
    pub comparison: Option<u16>,
    pub laps: Option<u16>,
    pub graph: u16,
    pub samples: usize,
}

const GUTTER: u16 = 6;

pub fn clock_long(secs: f64) -> String {
    let secs = secs.max(0.0).round() as u32;
    if secs >= 3_600 {
        format!("{}:{:02}:{:02}", secs / 3_600, secs / 60 % 60, secs % 60)
    } else {
        format!("{}:{:02}", secs / 60, secs % 60)
    }
}

fn speed_pace(speed: f64) -> String {
    if speed > 0.5 {
        format!("{}/km", pace(1_000.0 / speed))
    } else {
        "–".into()
    }
}

pub fn pair_of(report: &Report, day: usize, pair: usize) -> (Option<&Run>, Option<&Planned>) {
    let entry = &report.calendar[day];
    let (run, plan) = entry.pairs().get(pair).copied().unwrap_or_default();
    (run.map(|r| &entry.runs[r]), plan.map(|p| &entry.plans[p]))
}

pub fn render(
    report: &Report,
    day: usize,
    pair: usize,
    cursor: &Cursor,
    load: Option<&Load>,
    style: graph::Style,
    (width, height): (u16, u16),
) -> (Buffer, Frame) {
    let (run, plan) = pair_of(report, day, pair);
    let streams = match load {
        Some(Load::Ready(streams)) => Some(streams),
        _ => None,
    };
    let windows = match (run, plan, streams) {
        (Some(r), Some(p), Some(s)) if r.plan.is_some() && p.done => {
            let mut windows = crate::targets::windows(&p.steps, &report.zones, s);
            crate::targets::align(&mut windows, &r.laps, s, &cursor.pins);
            windows
        }
        _ => vec![],
    };
    let compare_height = crate::targets::height(&windows);
    let laps_height = run
        .filter(|r| !r.laps.is_empty())
        .map_or(0, |r| r.laps.len() as u16 + 3);
    let plan_height = plan.map_or(0, |p| {
        5 + if p.steps.is_empty() {
            0
        } else {
            1 + p.steps.len() as u16
        }
    });
    let charts_height = if run.is_some() {
        height.saturating_sub(1 + 3 + 4).clamp(14, 40)
    } else {
        0
    };
    let run_height = if run.is_some() {
        3 + charts_height + 4
    } else {
        0
    };
    let total = 1
        + run_height
        + compare_height
        + laps_height
        + plan_height
        + u16::from(run.is_none() && plan.is_none());
    let mut buf = Buffer::empty(Rect::new(0, 0, width, total.max(height)));
    let mut frame = Frame::default();

    let entry = &report.calendar[day];
    let pairs = entry.pairs();
    let (text, color) = status(
        report,
        day,
        entry,
        pairs.get(pair).copied().unwrap_or_default(),
    );
    let mut right = vec![Span::styled(text, Style::new().fg(color).bold())];
    if pairs.len() > 1 {
        right.push(Span::styled(
            format!("  {}/{}", pair + 1, pairs.len()),
            MUTED,
        ));
    }
    let title = Rect::new(0, 0, width, 1);
    Paragraph::new(Line::from(vec![
        Span::styled(" INTERVALS.ICU ", Style::new().fg(ACTUAL).bold()),
        Span::styled(
            format!("/ {}", report.date(day).format("%A %d %B %Y")),
            MUTED,
        ),
    ]))
    .render(title, &mut buf);
    Paragraph::new(Line::from(right).right_aligned()).render(
        Rect {
            width: width.saturating_sub(1),
            ..title
        },
        &mut buf,
    );

    let mut y = 1;
    if let Some(run) = run {
        summary(run, Rect::new(0, y, width, 3), &mut buf);
        y += 3;
        let area = Rect::new(0, y, width, charts_height);
        frame = charts(
            run,
            load,
            cursor,
            (&report.zones, &windows),
            style,
            area,
            &mut buf,
        );
        y += charts_height;
        range(run, streams, cursor, Rect::new(0, y, width, 4), &mut buf);
        y += 4;
        if compare_height > 0
            && let Some(s) = streams
        {
            frame.comparison = Some(y);
            frame.assignments = crate::targets::assignments(&windows);
            crate::targets::compare(
                &mut buf,
                Rect::new(0, y, width, compare_height),
                &windows,
                s,
                cursor.correcting,
            );
            y += compare_height;
        }
        if laps_height > 0 {
            frame.laps = Some(y);
            laps(
                run,
                streams,
                cursor,
                Rect::new(0, y, width, laps_height),
                &mut buf,
            );
            y += laps_height;
        }
    }
    if let Some(plan) = plan {
        workout(
            plan,
            &report.zones,
            Rect::new(0, y, width, plan_height),
            &mut buf,
        );
    } else if run.is_none() {
        Paragraph::new("Rest day")
            .fg(EDGE)
            .centered()
            .render(Rect::new(0, y, width, 1), &mut buf);
    }
    (buf, frame)
}

fn summary(run: &Run, area: Rect, buf: &mut Buffer) {
    let facts = format!(
        " {} · {:.2} km{} ",
        clock_long(run.session.secs),
        run.session.km,
        run.session
            .load
            .map_or(String::new(), |l| format!(" · L{l:.0}"))
    );
    let title = format!("Run · {}", run.session.name);
    let block = panel(&title).title(Line::styled(facts, Style::new().bold()).right_aligned());
    let inner = block.inner(area);
    block.render(area, buf);
    let label = |text: &str| Span::styled(format!("{text} "), MUTED);
    let mut spans = vec![Span::raw(" ")];
    if let Some(speed) = run.speed {
        spans.extend([
            label("Pace"),
            Span::styled(speed_pace(speed), ACTUAL),
            Span::raw("   "),
        ]);
    }
    if let Some(gap) = run.gap {
        spans.extend([
            label("GAP"),
            Span::styled(speed_pace(gap), ACTUAL),
            Span::raw("   "),
        ]);
    }
    if let Some(hr) = run.hr {
        spans.extend([
            label("HR"),
            Span::styled(format!("{hr:.0}"), FATIGUE),
            label(" avg"),
        ]);
        if let Some(max) = run.max_hr {
            spans.extend([Span::styled(format!("{max:.0}"), FATIGUE), label(" max")]);
        }
        spans.push(Span::raw("  "));
    }
    if let Some(cadence) = run.cadence {
        spans.extend([label("Cadence"), Span::raw(format!("{cadence:.0} spm"))]);
    }
    Paragraph::new(Line::from(spans)).render(inner, buf);
}

struct Bucket {
    x: f64,
    speed: Option<f64>,
    hr: Option<f64>,
}

fn buckets(streams: &Streams, count: usize, (first, last): (usize, usize)) -> Vec<Bucket> {
    let t0 = streams.time[first];
    let span = (streams.time[last] - t0).max(1.);
    let count = count.min(last - first + 1);
    let mut sums = vec![[0.0; 4]; count];
    for i in first..=last {
        let b = (((streams.time[i] - t0) / span * count as f64) as usize).min(count - 1);
        if let Some(speed) = streams.speed[i] {
            sums[b][0] += speed;
            sums[b][1] += 1.0;
        }
        if let Some(hr) = streams.hr[i].filter(|&h| h > 0.0) {
            sums[b][2] += hr;
            sums[b][3] += 1.0;
        }
    }
    sums.iter()
        .enumerate()
        .map(|(b, s)| Bucket {
            x: span * (b as f64 + 0.5) / count as f64,
            speed: (s[1] > 0.0).then(|| s[0] / s[1]).filter(|&v| v > 0.8),
            hr: (s[3] > 0.0).then(|| s[2] / s[3]),
        })
        .collect()
}

fn percentile(values: &mut [f64], p: f64) -> f64 {
    values.sort_by(f64::total_cmp);
    values[((values.len() - 1) as f64 * p).round() as usize]
}

/// Splits a series wherever its zone changes, repeating the joint so the line stays connected.
fn segments(points: impl Iterator<Item = (f64, Option<f64>, u8)>) -> Vec<(Vec<(f64, f64)>, u8)> {
    let mut out = Vec::new();
    let mut line: Vec<(f64, f64)> = Vec::new();
    let mut zone = 0;
    for (x, value, z) in points {
        let Some(y) = value else {
            if !line.is_empty() {
                out.push((std::mem::take(&mut line), zone));
            }
            continue;
        };
        if let Some(&joint) = line.last()
            && z != zone
        {
            out.push((std::mem::replace(&mut line, vec![joint]), zone));
        }
        zone = z;
        line.push((x, y));
    }
    if !line.is_empty() {
        out.push((line, zone));
    }
    out
}

fn plot(
    area: Rect,
    buf: &mut Buffer,
    style: graph::Style,
    span: f64,
    bounds: [f64; 2],
    series: &[(Vec<(f64, f64)>, u8)],
    fallback: Color,
) {
    let traces = series
        .iter()
        .map(|(points, zone)| Trace {
            points,
            color: if *zone == 0 {
                fallback
            } else {
                zone_color(*zone)
            },
        })
        .collect();
    graph::draw(buf, area, style, [0.0, span], bounds, &[traces]);
}

fn ticks(buf: &mut Buffer, x: u16, area: Rect, [lo, hi]: [f64; 2], values: &[(f64, String)]) {
    let mut last: Option<f64> = None;
    for (value, label) in values {
        let row = ((hi - value) / (hi - lo) * f64::from(area.height - 1)).round();
        if !(0.0..f64::from(area.height)).contains(&row)
            || last.is_some_and(|l| (row - l).abs() < 2.0)
        {
            continue;
        }
        last = Some(row);
        Paragraph::new(format!("{label:>4} ┤"))
            .fg(MUTED)
            .render(Rect::new(x, area.y + row as u16, GUTTER, 1), buf);
    }
}

fn charts(
    run: &Run,
    load: Option<&Load>,
    cursor: &Cursor,
    (zones, windows): (&Zones, &[crate::targets::Window]),
    style: graph::Style,
    area: Rect,
    buf: &mut Buffer,
) -> Frame {
    let mut title = "Pace · min/km".to_string();
    if cursor.zoom().is_some() {
        title.push_str(&format!(" · ZOOM {}", cursor.levels.len()))
    }
    if !windows.is_empty() && !cursor.hide_targets && area.width >= 53 {
        title.push_str(if crate::targets::matched(windows) {
            " · targets on work laps"
        } else {
            " · shaded plan from start"
        })
    }
    let block = panel(&title);
    let inner = block.inner(area);
    block.render(area, buf);
    let streams = match load {
        Some(Load::Ready(streams)) => streams,
        Some(Load::Failed(err)) => {
            Paragraph::new(format!("Could not load streams: {err}"))
                .fg(HARD)
                .centered()
                .wrap(ratatui::widgets::Wrap { trim: true })
                .render(
                    Rect {
                        y: inner.y + inner.height / 2,
                        ..inner
                    },
                    buf,
                );
            return Frame::default();
        }
        _ => {
            Paragraph::new(format!("Loading streams for {}…", run.session.name))
                .fg(MUTED)
                .centered()
                .render(
                    Rect {
                        y: inner.y + inner.height / 2,
                        height: 1,
                        ..inner
                    },
                    buf,
                );
            return Frame::default();
        }
    };
    let graph = inner.width.saturating_sub(GUTTER + 1);
    let pace_height = (inner.height - 4) / 2;
    let hr_height = inner.height - 4 - pace_height;
    let pace_area = Rect::new(inner.x + GUTTER, inner.y, graph, pace_height);
    let divider = inner.y + pace_height;
    let hr_area = Rect::new(pace_area.x, divider + 1, graph, hr_height);
    let axis = hr_area.bottom();

    for x in area.x..area.right() {
        buf[(x, divider)].set_symbol("─").set_fg(EDGE);
    }
    buf[(area.x, divider)].set_symbol("├");
    buf[(area.right() - 1, divider)].set_symbol("┤");
    Paragraph::new(Line::styled(" Heart rate · bpm ", Style::new().bold()))
        .render(Rect::new(area.x + 1, divider, 20, 1), buf);

    let (first, last) = cursor
        .zoom()
        .filter(|&(a, b)| a < b && b < streams.len())
        .unwrap_or((0, streams.len() - 1));
    let t0 = streams.time[first];
    let offset = t0 - streams.time[0];
    let span = (streams.time[last] - t0).max(1.);
    let points = buckets(streams, usize::from(graph.max(1)) * 2, (first, last));

    let mut speeds: Vec<f64> = points.iter().filter_map(|b| b.speed).collect();
    if !speeds.is_empty() {
        let (lo, hi) = (percentile(&mut speeds, 0.05), percentile(&mut speeds, 0.97));
        let pad = ((hi - lo) * 0.08).max(0.15);
        let bounds = [(lo - pad).max(0.3), hi + pad];
        let bounds = if cursor.hide_targets {
            bounds
        } else {
            crate::targets::include_targets(bounds, offset, span, windows)
        };
        let series = segments(points.iter().map(|b| {
            let speed = b.speed.map(|s| s.clamp(bounds[0], bounds[1]));
            (
                b.x,
                speed,
                b.speed.and_then(|s| zones.speed_zone(s)).unwrap_or(0),
            )
        }));
        plot(pace_area, buf, style, span, bounds, &series, ACTUAL);
        if !cursor.hide_targets {
            crate::targets::shade(buf, pace_area, bounds, offset, span, windows);
        }
        let (fast, slow) = (1_000.0 / bounds[1], 1_000.0 / bounds[0]);
        let step = if slow - fast > 240.0 { 60.0 } else { 30.0 };
        let labels: Vec<_> = (0..)
            .map(|k| (fast / step).ceil() * step + step * f64::from(k))
            .take_while(|&p| p <= slow)
            .map(|p| (1_000.0 / p, pace(p)))
            .collect();
        ticks(buf, inner.x, pace_area, bounds, &labels);
    }
    let heart: Vec<f64> = points.iter().filter_map(|b| b.hr).collect();
    if !heart.is_empty() {
        let lo = (heart.iter().copied().fold(f64::INFINITY, f64::min) / 10.0).floor() * 10.0;
        let hi = ((heart.iter().copied().fold(0.0, f64::max) / 10.0).ceil() * 10.0).max(lo + 20.0);
        let series = segments(
            points
                .iter()
                .map(|b| (b.x, b.hr, b.hr.and_then(|h| zones.hr_zone(h)).unwrap_or(0))),
        );
        plot(hr_area, buf, style, span, [lo, hi], &series, FATIGUE);
        let step = if (hi - lo) / 10.0 <= f64::from(hr_height) {
            10.0
        } else {
            20.0
        };
        let labels: Vec<_> = (0..)
            .map(|k| lo + step * f64::from(k))
            .take_while(|&v| v <= hi)
            .map(|v| (v, format!("{v:.0}")))
            .collect();
        ticks(buf, inner.x, hr_area, [lo, hi], &labels);
    }

    let column = |i: usize| {
        let t = streams.time[i.clamp(first, last)] - t0;
        pace_area.x + (t / span * f64::from(graph.saturating_sub(1))).round() as u16
    };
    let rows = (pace_area.y..pace_area.bottom()).chain(hr_area.y..hr_area.bottom());
    let highlight = cursor.span().map(|(a, b)| (column(a), column(b)));
    let mark_color = if cursor.mark.is_some() {
        ORANGE
    } else {
        ACCENT
    };
    if let Some((a, b)) = highlight {
        for y in rows.clone() {
            for x in pace_area.x..pace_area.right() {
                if (x < a || x > b) && buf[(x, y)].symbol() != " " {
                    buf[(x, y)].set_fg(EDGE);
                }
            }
        }
    }
    let at = column(cursor.at);
    for y in rows {
        let cell = &mut buf[(at, y)];
        if cell.symbol() == " " {
            cell.set_symbol("│").set_fg(ACCENT);
        } else {
            cell.set_style(Style::new().fg(Color::White).bold());
        }
    }
    for x in pace_area.x..pace_area.right() {
        let inside = highlight.is_some_and(|(a, b)| (a..=b).contains(&x));
        buf[(x, axis)]
            .set_symbol(if inside { "━" } else { "─" })
            .set_style(if inside {
                Style::new().fg(mark_color).bold()
            } else {
                Style::new().fg(EDGE)
            });
    }
    buf[(at, axis)].set_symbol("◆").set_fg(ACCENT);

    let labels = Rect::new(pace_area.x, axis + 1, graph, 1);
    for k in 0..=4u16 {
        let text = clock_long(offset + span * f64::from(k) / 4.0);
        let len = text.chars().count() as u16;
        let x = pace_area.x + graph.saturating_sub(1) * k / 4;
        let x = match k {
            0 => x,
            4 => (x + 1).saturating_sub(len),
            _ => x.saturating_sub(len / 2),
        };
        Paragraph::new(text)
            .fg(MUTED)
            .render(Rect::new(x, labels.y, len, 1).intersection(labels), buf);
    }

    let i = cursor.at.min(streams.len() - 1);
    let mut readout = vec![Span::styled(
        format!("◆ {}", clock_long(streams.time[i] - streams.time[0])),
        Style::new().fg(ACCENT).bold(),
    )];
    if let Some(speed) = streams.speed[i] {
        let zone = zones.speed_zone(speed).unwrap_or(0);
        readout.push(Span::styled(
            format!("  {}", speed_pace(speed)),
            if zone == 0 { ACTUAL } else { zone_color(zone) },
        ));
    }
    if let Some(hr) = streams.hr[i] {
        readout.push(Span::styled(format!("  {hr:.0} bpm"), FATIGUE));
    }
    if let Some(m) = streams.distance[i] {
        readout.push(Span::styled(format!("  {:.2} km", m / 1_000.0), MUTED));
    }
    if let Some(c) = streams.cadence[i].filter(|&c| c > 0.0) {
        readout.push(Span::styled(format!("  {c:.0} spm"), MUTED));
    }
    let hint = if cursor.zoom().is_some() && cursor.mark.is_none() && cursor.zoom() == cursor.range
    {
        Span::styled(format!("{BACK} zoom out "), ACCENT)
    } else if cursor.mark.is_some() {
        Span::styled(format!("{MARK} ends the range "), ORANGE)
    } else if cursor.range.is_some() {
        Span::styled(
            if cursor.zoom().is_some() {
                format!("{ZOOM} zoom · {BACK} out ")
            } else {
                format!("{ZOOM} zoom · {BACK} clear ")
            },
            MUTED,
        )
    } else {
        Span::styled(format!("{MARK} marks a range "), MUTED)
    };
    let row = Rect::new(inner.x + 1, axis + 2, inner.width.saturating_sub(1), 1);
    Paragraph::new(Line::from(readout)).render(row, buf);
    Paragraph::new(Line::from(hint).right_aligned()).render(row, buf);
    Frame {
        graph,
        assignments: vec![],
        comparison: None,
        laps: None,
        samples: streams.len(),
    }
}

fn stats_line(stats: &Stats) -> Line<'static> {
    let label = |text: &str| Span::styled(format!("{text} "), MUTED);
    let mut spans = vec![
        Span::raw(" "),
        label("Time"),
        Span::styled(clock_long(stats.secs), Style::new().bold()),
        Span::raw("   "),
        label("Dist"),
        Span::styled(
            format!("{:.2} km", stats.meters / 1_000.0),
            Style::new().bold(),
        ),
        Span::raw("   "),
        label("Pace"),
        Span::styled(
            stats
                .pace()
                .map_or("–".into(), |p| format!("{}/km", pace(p))),
            Style::new().fg(ACTUAL).bold(),
        ),
    ];
    if let Some([avg, _, max]) = stats.hr {
        spans.extend([
            Span::raw("   "),
            label("HR"),
            Span::styled(format!("{avg:.0}"), Style::new().fg(FATIGUE).bold()),
            label(" avg"),
            Span::styled(format!("{max:.0}"), Style::new().fg(FATIGUE).bold()),
            label(" max"),
        ]);
    }
    Line::from(spans)
}

fn range(run: &Run, streams: Option<&Streams>, cursor: &Cursor, area: Rect, buf: &mut Buffer) {
    let span = cursor.span();
    let name = match cursor.lap {
        Some(n) if cursor.mark.is_none() && n < run.laps.len() => format!(
            "Lap {} · {}",
            n + 1,
            if run.laps[n].work { "work" } else { "rest" }
        ),
        _ if cursor.mark.is_some() => "Range · measuring".into(),
        _ => "Range".into(),
    };
    let mut block = panel(&name);
    if let (Some((a, b)), Some(s)) = (span, streams) {
        let t0 = s.time[0];
        let at = |i: usize| clock_long(s.time[i.min(s.len() - 1)] - t0);
        block = block.title(
            Line::styled(
                format!(" {} → {} ", at(a), at(b)),
                Style::new()
                    .fg(if cursor.mark.is_some() {
                        ORANGE
                    } else {
                        ACCENT
                    })
                    .bold(),
            )
            .right_aligned(),
        );
    }
    let inner = block.inner(area);
    block.render(area, buf);
    let lines = match (span, streams) {
        (Some((a, b)), Some(s)) => vec![stats_line(&s.stats(a, b))],
        _ => vec![Line::styled(
            format!(
                " {MARK} at two points measures between them. {ROW_DOWN}/{ROW_UP} steps through laps."
            ),
            MUTED,
        )],
    };
    Paragraph::new(lines).render(inner, buf);
}

fn laps(run: &Run, streams: Option<&Streams>, cursor: &Cursor, area: Rect, buf: &mut Buffer) {
    let block =
        panel("Laps").title(Line::styled(" avg · best · min · max ", MUTED).right_aligned());
    let inner = block.inner(area);
    block.render(area, buf);
    let rows = run.laps.iter().enumerate().map(|(n, lap)| {
        let stats = streams.map(|s| s.stats(lap.start, lap.end));
        let selected = cursor.lap == Some(n);
        let value = |f: &dyn Fn(&Stats) -> Option<String>| {
            stats.as_ref().and_then(f).unwrap_or_else(|| "…".into())
        };
        let zone = lap.zone.unwrap_or(0);
        let row = Row::new([
            Cell::new(format!("{}{}", if selected { "▶" } else { " " }, n + 1)),
            Cell::new(if lap.work { "Work" } else { "Rest" }).fg(if lap.work {
                Color::White
            } else {
                MUTED
            }),
            Cell::new(value(&|s| Some(clock_long(s.secs)))),
            Cell::new(value(&|s| Some(format!("{:.2}", s.meters / 1_000.0)))),
            Cell::new(value(&|s| s.pace().map(pace))).fg(if zone == 0 {
                ACTUAL
            } else {
                zone_color(zone)
            }),
            Cell::new(value(&|s| s.best.map(pace))),
            Cell::new(value(&|s| s.hr.map(|h| format!("{:.0}", h[0])))).fg(FATIGUE),
            Cell::new(value(&|s| s.hr.map(|h| format!("{:.0}", h[1])))).fg(MUTED),
            Cell::new(value(&|s| s.hr.map(|h| format!("{:.0}", h[2])))).fg(FATIGUE),
            Cell::new(value(&|s| s.cadence.map(|c| format!("{c:.0}")))).fg(MUTED),
            Cell::new(if zone == 0 {
                String::new()
            } else {
                format!("Z{zone}")
            })
            .fg(zone_color(zone)),
        ]);
        if selected {
            row.style(Style::new().fg(ACCENT).bg(TINT).bold())
        } else {
            row
        }
    });
    Table::new(
        rows,
        [3, 5, 8, 6, 6, 6, 4, 4, 4, 4, 3].map(Constraint::Length),
    )
    .column_spacing(1)
    .header(
        Row::new([
            "  #", "Type", "Time", "Km", "Pace", "Best", "HR", "Min", "Max", "Cad", "Zn",
        ])
        .style(Style::new().fg(MUTED).bold()),
    )
    .render(
        Rect {
            x: inner.x + 1,
            width: inner.width.saturating_sub(1),
            ..inner
        },
        buf,
    );
}

fn target(step: &Step, zones: &Zones) -> (String, String) {
    let Some([a, b]) = step.pace else {
        return (String::new(), String::new());
    };
    let percent = if a == b {
        format!("{a:.0}%")
    } else {
        format!("{a:.0}–{b:.0}%")
    };
    let paces = match (zones.pace_at(a), zones.pace_at(b)) {
        (_, Some(fast)) if a < 40.0 => format!("≥ {}/km", pace(fast)),
        (Some(slow), Some(fast)) if a != b => format!("{}–{}/km", pace(slow), pace(fast)),
        (_, Some(fast)) => format!("{}/km", pace(fast)),
        _ => String::new(),
    };
    (percent, paces)
}

fn workout(plan: &Planned, zones: &Zones, area: Rect, buf: &mut Buffer) {
    let facts = format!(
        " {} · {:.1} km{} ",
        clock(plan.session.secs),
        plan.session.km,
        plan.session
            .load
            .map_or(String::new(), |l| format!(" · L{l:.0}"))
    );
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_set(DASHED)
        .border_style(PLAN)
        .title(Line::styled(
            format!(" Plan · {} ", plan.session.name),
            Style::new().bold(),
        ))
        .title(Line::styled(facts, Style::new().fg(PLAN).bold()).right_aligned());
    let inner = block.inner(area);
    block.render(area, buf);
    profile(
        buf,
        Rect::new(inner.x + 1, inner.y, inner.width.saturating_sub(2), 3),
        &plan.session.profile,
    );
    for (n, step) in plan.steps.iter().enumerate() {
        let y = inner.y + 4 + n as u16;
        let indent = 1 + 2 * u16::from(step.depth);
        let row = Rect::new(
            inner.x + indent,
            y,
            inner.width.saturating_sub(indent + 1),
            1,
        );
        Paragraph::new(step_line(step, zones)).render(row, buf);
    }
}

/// Keep short steps readable to the nearest metre.
pub(crate) fn distance(meters: f64) -> String {
    let m = meters.round();
    if m < 1000. || m % 10. != 0. {
        format!("{m} m")
    } else {
        format!("{} km", m / 1000.)
    }
}

/// A step's label, duration, target and zone, or just a repeat count.
pub fn step_line(step: &Step, zones: &Zones) -> Line<'static> {
    if step.reps.is_some() {
        return Line::from(Span::styled(
            step.label.clone(),
            Style::new().fg(PLAN).bold(),
        ));
    }
    let (percent, paces) = target(step, zones);
    let amount = step.meters.map_or_else(|| clock_long(step.secs), distance);
    let zone = step.zone.unwrap_or(0);
    let width = 13 - 2 * usize::from(step.depth.min(6));
    Line::from(vec![
        Span::styled(format!("{:<width$}", step.label), Style::new().bold()),
        Span::raw(format!("{amount:>7}  ")),
        Span::styled(format!("{percent:>7}  "), MUTED),
        Span::styled(format!("{paces:<15}"), PLAN),
        Span::styled(
            if zone == 0 {
                String::new()
            } else {
                format!("Z{zone}")
            },
            Style::new().fg(zone_color(zone)).bold(),
        ),
    ])
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::ui::text;
    use serde_json::json;

    /// 45 minutes: easy, four 5 minute reps at 3 m/s with 90 s rests, easy.
    pub(crate) fn streams() -> Streams {
        let mut time = Vec::new();
        let mut speed = Vec::new();
        let mut hr = Vec::new();
        let mut distance = Vec::new();
        let mut d = 0.0;
        for t in 0..2700 {
            let rep = (660..2220).contains(&t) && (t - 660) % 390 < 300;
            let v = if rep { 3.0 } else { 2.4 };
            time.push(f64::from(t));
            speed.push(Some(v));
            hr.push(Some(if rep { 158.0 } else { 140.0 }));
            distance.push(Some(d));
            d += v;
        }
        let raw = json!([
            {"type":"time","data":time}, {"type":"velocity_smooth","data":speed},
            {"type":"heartrate","data":hr}, {"type":"distance","data":distance},
            {"type":"cadence","data":vec![80; 2700]}]);
        Streams::from_raw(serde_json::from_value(raw).unwrap()).unwrap()
    }

    pub(crate) fn report() -> Report {
        let run = json!({"id":"i217772515", "start_date_local":"2026-12-03T12:40:11", "type":"Run", "name":"Sub-T 4x5m",
            "moving_time":2700, "distance":6900, "icu_training_load":54, "average_heartrate":147, "max_heartrate":168,
            "average_speed":2.631, "gap":2.629, "average_cadence":80, "compliance":114.9, "paired_event_id":163047593});
        let mut laps =
            vec![json!({"type":"WORK","start_index":0,"end_index":660,"moving_time":660,"zone":2})];
        for k in 0..4 {
            let s = 660 + 390 * k;
            laps.push(json!({"type":"WORK","start_index":s,"end_index":s + 300,"moving_time":300,"zone":3}));
            laps.push(json!({"type":"RECOVERY","start_index":s + 300,"end_index":s + 390,"moving_time":90,"zone":1}));
        }
        laps.push(
            json!({"type":"WORK","start_index":2220,"end_index":2699,"moving_time":479,"zone":2}),
        );
        crate::data::tests::filled(
            json!([run]),
            json!([crate::data::tests::sub_t()]),
            json!([{"id":"i217772515","icu_intervals":laps}]),
        )
    }

    #[test]
    fn step_distances_do_not_round_short_reps_to_tenths_of_a_kilometre() {
        assert_eq!(distance(50.), "50 m");
        assert_eq!(distance(1005.), "1005 m");
        assert_eq!(distance(1250.), "1.25 km");
    }
    #[test]
    fn detail_shows_summary_charts_range_and_laps() {
        let report = report();
        let streams = Load::Ready(streams());
        let mut cursor = Cursor {
            at: 700,
            ..Cursor::default()
        };
        let (buf, frame) = render(
            &report,
            3,
            0,
            &cursor,
            Some(&streams),
            graph::Style::Braille,
            (120, 40),
        );
        assert_eq!((frame.graph, frame.samples), (111, 2700));
        let plain = text(&buf, false);
        for needle in [
            "Thursday 03 December 2026",
            "✓ 115%",
            "Run · Sub-T 4x5m",
            "45:00 · 6.90 km · L54",
            "Pace 6:20/km",
            "HR 147 avg 168 max",
            "Heart rate · bpm",
            "◆ 11:40  5:33/km  158 bpm",
            "Space marks a range",
            "Laps",
            "Zn",
            "Plan · Sub-T 4x5m",
            "48m · 6.9 km · L47",
            "4×",
            "Interval",
            "92–93%",
            "5:48–5:44/km",
            "≥ 8:53/km",
            "Cooldown",
        ] {
            assert!(plain.contains(needle), "missing {needle}\n{plain}");
        }
        assert!(
            plain.contains("5:30 ┤") && plain.contains(" 160 ┤"),
            "{plain}"
        );
        cursor.lap = Some(1);
        cursor.range = Some((660, 960));
        let plain = text(
            &render(
                &report,
                3,
                0,
                &cursor,
                Some(&streams),
                graph::Style::Braille,
                (120, 40),
            )
            .0,
            false,
        );
        assert!(
            plain.contains("Lap 2 · work") && plain.contains("11:00 → 16:00"),
            "{plain}"
        );
        assert!(
            plain.contains("Time 5:00   Dist 0.90 km   Pace 5:33/km   HR 158 avg 158 max"),
            "{plain}"
        );
        assert!(
            plain.contains("▶2  Work  5:00     0.90   5:33   5:33   158  158  158  160  Z3"),
            "{plain}"
        );
        if std::env::var_os("INTERVALS_PREVIEW").is_some() {
            println!("{plain}");
        }
    }

    #[test]
    fn detail_waits_for_streams_and_reports_failures() {
        let report = report();
        let cursor = Cursor::default();
        let pending = text(
            &render(
                &report,
                3,
                0,
                &cursor,
                Some(&Load::Pending),
                graph::Style::Braille,
                (100, 30),
            )
            .0,
            false,
        );
        assert!(pending.contains("Loading streams for Sub-T 4x5m…"));
        assert!(pending.contains("…"));
        let failed = Load::Failed("HTTP 404".into());
        let failed = text(
            &render(
                &report,
                3,
                0,
                &cursor,
                Some(&failed),
                graph::Style::Braille,
                (100, 30),
            )
            .0,
            false,
        );
        assert!(failed.contains("Could not load streams: HTTP 404"));
    }
}
