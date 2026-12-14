//! Prescribed targets on matched work laps or the original schedule.
use crate::{
    data::{Lap, Step, Streams, Zones},
    days::pace,
    detail::clock_long,
    ui::{EASY, MUTED, ORANGE, PLAN, TINT, panel},
};
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::Style,
    text::{Line, Span},
    widgets::{Paragraph, Widget},
};

pub struct Window {
    start: f64,
    end: f64,
    fast: f64,
    slow: f64,
    work: bool,
    lap: Option<usize>,
}

fn expand<'a>(steps: &'a [Step], out: &mut Vec<&'a Step>) {
    let mut rest = steps;
    while let Some((step, tail)) = rest.split_first() {
        rest = tail;
        if let Some(n) = step.reps {
            let len = tail.iter().take_while(|s| s.depth > step.depth).count();
            let (group, next) = tail.split_at(len);
            for _ in 0..n {
                expand(group, out);
            }
            rest = next;
        } else {
            out.push(step);
        }
    }
}

pub fn windows(steps: &[Step], zones: &Zones, s: &Streams) -> Vec<Window> {
    let mut all = vec![];
    expand(steps, &mut all);
    let mut result = vec![];
    let mut start = 0.;
    for step in all {
        let end = if let Some(m) = step.meters {
            let first = index(s, start);
            let Some(d) = s.distance.get(first).copied().flatten() else {
                break;
            };
            let last =
                (first..s.len()).find(|&i| s.distance[i].is_some_and(|distance| distance >= d + m));
            last.map_or(f64::INFINITY, |i| s.time[i] - s.time[0])
        } else {
            start + step.secs
        };
        if end <= start {
            break;
        }
        if let Some([a, b]) = step.pace
            && a.min(b) >= 40.
            && let (Some(a), Some(b)) = (zones.pace_at(a), zones.pace_at(b))
        {
            let work = matches!(
                step.label.to_ascii_lowercase().as_str(),
                "interval" | "active" | "work"
            ) || (step.zone.is_some_and(|z| z >= 3)
                && !matches!(
                    step.label.to_ascii_lowercase().as_str(),
                    "warmup" | "cooldown" | "recovery" | "rest"
                ));
            result.push(Window {
                start,
                end,
                fast: a.min(b),
                slow: a.max(b),
                work,
                lap: None,
            });
        }
        if !end.is_finite() {
            break;
        }
        start = end;
    }
    result
}
// Match in order, leaving gaps on either side. A skipped rep must not
// transfer its target to the next lap.
pub fn align(windows: &mut Vec<Window>, laps: &[Lap], s: &Streams) {
    let work: Vec<_> = windows.iter().filter(|w| w.work).collect();
    let mut end = 0;
    let found: Vec<_> = laps
        .iter()
        .enumerate()
        .filter_map(|(i, l)| {
            if !l.work
                || l.zone.unwrap_or(0) < 3
                || l.start < end
                || l.start >= l.end
                || l.end >= s.len()
            {
                return None;
            }
            end = l.end;
            Some((
                i + 1,
                s.time[l.start] - s.time[0],
                s.time[l.end] - s.time[0],
            ))
        })
        .collect();
    let (mut i, mut j) = (work.len(), found.len());
    if i == 0 || j == 0 || i.saturating_mul(j) > 1_000_000 {
        return;
    }
    // A longer warmup shifts a complete set together. Only infer the
    // offset if every start and duration corroborates it.
    let shift = found[0].1 - work[0].start;
    let offset = if i == j
        && i >= 2
        && work.iter().zip(&found).all(|(w, &(_, start, end))| {
            let duration = w.end - w.start;
            (start - w.start - shift).abs() <= 0.4 * duration
                && (0.75..=1.25).contains(&((end - start) / duration))
        }) {
        shift
    } else {
        0.
    };
    let width = j + 1;
    let mut actions = vec![0u8; (i + 1) * width];
    let mut scores = vec![0.; width];
    for (r, w) in work.iter().enumerate() {
        let duration = w.end - w.start;
        let mut diagonal = 0.;
        for (c, &(_, start, end)) in found.iter().enumerate() {
            let above = scores[c + 1];
            let left = scores[c];
            let mut best = if above >= left { (above, 0) } else { (left, 1) };
            let ratio = (end - start) / duration;
            let drift = (start - w.start - offset).abs() / duration;
            if (0.75..=1.25).contains(&ratio) && drift <= 0.75 {
                let score = diagonal + 2. - drift - (ratio - 1.).abs();
                if score > best.0 {
                    best = (score, 2);
                }
            }
            diagonal = above;
            scores[c + 1] = best.0;
            actions[(r + 1) * width + c + 1] = best.1;
        }
    }
    if scores[j] == 0. {
        return;
    }
    windows.retain(|w| w.work);
    while i > 0 && j > 0 {
        match actions[i * width + j] {
            0 => i -= 1,
            1 => j -= 1,
            _ => {
                i -= 1;
                j -= 1;
                let (lap, start, end) = found[j];
                let w = &mut windows[i];
                w.start = start;
                w.end = end;
                w.lap = Some(lap);
            }
        }
    }
    for w in windows.iter_mut().filter(|w| w.lap.is_none()) {
        w.end = w.start;
    }
}
pub fn matched(windows: &[Window]) -> bool {
    windows.iter().any(|w| w.lap.is_some())
}

pub fn include_targets(
    mut bounds: [f64; 2],
    offset: f64,
    span: f64,
    windows: &[Window],
) -> [f64; 2] {
    for w in windows
        .iter()
        .filter(|w| w.start < w.end && w.start < offset + span && w.end > offset)
    {
        bounds[0] = bounds[0].min(1000. / w.slow - 0.05).max(0.3);
        bounds[1] = bounds[1].max(1000. / w.fast + 0.05);
    }
    bounds
}
fn index(s: &Streams, time: f64) -> usize {
    s.time.partition_point(|t| *t - s.time[0] < time)
}

pub fn shade(
    buf: &mut Buffer,
    area: Rect,
    bounds: [f64; 2],
    offset: f64,
    span: f64,
    windows: &[Window],
) {
    let [low, high] = bounds;
    let y = |speed: f64| {
        area.y
            + ((high - speed.clamp(low, high)) / (high - low) * f64::from(area.height - 1)).round()
                as u16
    };
    for x in 0..area.width {
        let time = offset + span * (f64::from(x) + 0.5) / f64::from(area.width);
        if let Some(w) = windows.iter().find(|w| time >= w.start && time < w.end) {
            let fast = 1000. / w.fast;
            let slow = 1000. / w.slow;
            if fast < low || slow > high {
                continue;
            }
            for row in y(fast)..=y(slow) {
                buf[(area.x + x, row)].set_bg(TINT);
            }
        }
    }
}
pub fn height(windows: &[Window]) -> u16 {
    let n = windows.iter().filter(|w| w.work).count();
    if n == 0 { 0 } else { n as u16 + 3 }
}
pub fn compare(buf: &mut Buffer, area: Rect, windows: &[Window], s: &Streams) {
    let aligned = matched(windows);
    let block = panel(if aligned {
        "Reps · matched work laps"
    } else {
        "Reps · scheduled windows from run start"
    });
    let inner = block.inner(area);
    block.render(area, buf);
    let mut lines = vec![Line::styled(
        " #    Start     Target/km     Actual   HR avg/max    Δ/km    Lap",
        Style::new().fg(MUTED).bold(),
    )];
    for (n, w) in windows.iter().filter(|w| w.work).enumerate() {
        let range = format!("{}-{}", pace(w.fast), pace(w.slow));
        let label = format!(" {:<3}  {:<9} {:<13} ", n + 1, clock_long(w.start), range);
        if aligned && w.lap.is_none() {
            lines.push(Line::from(vec![
                Span::styled(format!(" {:<3}  {:<9} {:<13} ", n + 1, "?", range), PLAN),
                Span::styled("no matching lap", MUTED),
            ]));
            continue;
        }
        let a = index(s, w.start);
        let b = index(s, w.end);
        if b >= s.len() || b <= a {
            lines.push(Line::from(vec![
                Span::styled(label, PLAN),
                Span::styled(if a >= s.len() { "missing" } else { "partial" }, MUTED),
            ]));
            continue;
        }
        let stats = s.stats(a, b);
        let hr = stats.hr.map_or("  ? / ?".into(), |[avg, _, max]| {
            format!("{avg:>3.0} / {max:.0}")
        });
        let (actual, delta, color) = match stats.pace() {
            Some(p) => {
                let diff = p.round() - p.round().clamp(w.fast.round(), w.slow.round());
                if diff == 0. {
                    (pace(p), "✓".to_string(), EASY)
                } else {
                    (pace(p), format!("{diff:+.0}s"), ORANGE)
                }
            }
            None => ("?".into(), "?".into(), MUTED),
        };
        lines.push(Line::from(vec![
            Span::styled(label, PLAN),
            Span::raw(format!("{actual:<8} {hr:<12}  ")),
            Span::styled(
                format!(
                    "{delta:<8}{}",
                    w.lap.map_or(String::new(), |n| n.to_string())
                ),
                color,
            ),
        ]));
    }
    Paragraph::new(lines).render(inner, buf);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shifted_reps_keep_their_lap_numbers() {
        let report = crate::detail::tests::report();
        let s = crate::detail::tests::streams();
        let day = &report.calendar[3];
        let mut w = windows(&day.plans[0].steps, &report.zones, &s);
        let mut laps = day.runs[0].laps.clone();
        laps[1].start += 60;
        align(&mut w, &laps[..6], &s);
        assert_eq!(
            w.iter().map(|w| w.lap).collect::<Vec<_>>(),
            [Some(2), Some(4), Some(6), None]
        );
        let mut w = windows(&day.plans[0].steps, &report.zones, &s);
        align(&mut w, &laps, &s);
        assert!(matched(&w));
        assert_eq!(w[0].start, 720.);
        assert_eq!(w[0].lap, Some(2));
    }
    #[test]
    fn extra_warmup_does_not_shift_a_complete_set_by_one_rep() {
        let report = crate::detail::tests::report();
        let s = crate::detail::tests::streams();
        let day = &report.calendar[3];
        let mut laps = day.runs[0].laps.clone();
        for lap in &mut laps {
            lap.start += 390;
            lap.end += 390;
        }
        let mut w = windows(&day.plans[0].steps, &report.zones, &s);
        align(&mut w, &laps, &s);
        assert_eq!(
            w.iter().map(|w| w.lap).collect::<Vec<_>>(),
            [Some(2), Some(4), Some(6), Some(8)]
        );
        assert_eq!(w[0].start, 1050.);
    }
    #[test]
    fn missing_middle_and_extra_laps_do_not_shift_later_targets() {
        let report = crate::detail::tests::report();
        let s = crate::detail::tests::streams();
        let day = &report.calendar[3];
        let mut laps = day.runs[0].laps.clone();
        laps[0].zone = Some(3);
        laps[0].end = 300;
        laps[3].work = false;
        let mut w = windows(&day.plans[0].steps, &report.zones, &s);
        align(&mut w, &laps, &s);
        assert_eq!(
            w.iter().map(|w| w.lap).collect::<Vec<_>>(),
            [Some(2), None, Some(6), Some(8)]
        );
        let area = Rect::new(0, 0, 80, 7);
        let mut buf = Buffer::empty(area);
        compare(&mut buf, area, &w, &s);
        assert!(crate::ui::text(&buf, false).contains("no matching lap"));
        let mut w = windows(&day.plans[0].steps, &report.zones, &s);
        align(&mut w, &laps[..1], &s);
        assert!(!matched(&w));
    }
    #[test]
    fn scheduled_steps_expand_without_using_detected_laps() {
        let report = crate::detail::tests::report();
        let s = crate::detail::tests::streams();
        let w = windows(&report.calendar[3].plans[0].steps, &report.zones, &s);
        assert_eq!(height(&w), 7);
        let reps = w
            .iter()
            .filter(|w| w.work)
            .map(|w| (w.start, w.end))
            .collect::<Vec<_>>();
        assert_eq!(
            reps,
            [(660., 960.), (1050., 1350.), (1440., 1740.), (1830., 2130.)]
        );
        let area = Rect::new(0, 0, 80, 7);
        let mut buf = Buffer::empty(area);
        compare(&mut buf, area, &w, &s);
        let text = crate::ui::text(&buf, false);
        assert!(
            text.contains("5:33") && text.contains("158 / 158") && text.contains("-11s"),
            "{text}"
        );
    }
}
