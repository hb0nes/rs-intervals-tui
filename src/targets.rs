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
    pub lap: Option<usize>,
    confidence: &'static str,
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
                confidence: "plan",
            });
        }
        if !end.is_finite() {
            break;
        }
        start = end;
    }
    result
}
// A pin selects a one-based lap, or zero to leave this rep empty.
// Solve each section between pins independently so no lap is reused.
pub fn align(windows: &mut Vec<Window>, laps: &[Lap], s: &Streams, pins: &crate::local::Pins) {
    let mut work: Vec<_> = windows.iter_mut().filter(|w| w.work).collect();
    if work.is_empty() || s.len() == 0 {
        return;
    }
    let mut first = 0;
    let mut start = 0;
    let mut earliest = 0;
    let mut shift = 0.;
    for (&rep, &lap) in pins {
        if rep >= work.len() {
            continue;
        }
        if lap == 0 {
            work[rep].confidence = "skip";
            continue;
        }
        let Some(l) = laps.get(lap - 1) else { continue };
        if l.start < earliest || l.start >= l.end || l.end >= s.len() {
            continue;
        }
        auto(
            &mut work[first..rep],
            laps,
            s,
            start..lap - 1,
            earliest..l.start,
            shift,
        );
        let w = &mut work[rep];
        shift = s.time[l.end] - s.time[0] - w.end;
        w.start = s.time[l.start] - s.time[0];
        w.end = s.time[l.end] - s.time[0];
        w.lap = Some(lap);
        w.confidence = "manual";
        first = rep + 1;
        start = lap;
        earliest = l.end;
    }
    auto(
        &mut work[first..],
        laps,
        s,
        start..laps.len(),
        earliest..s.len(),
        shift,
    );
    // A recorded recovery can explain a large delay. Only suggest
    // the immediately following work lap when its duration agrees.
    for i in 1..work.len() {
        let Some(prev) = work[i - 1].lap else {
            continue;
        };
        if work[i].lap.is_some() || work[i].confidence == "skip" {
            continue;
        }
        let (Some(rest), Some(l)) = (laps.get(prev), laps.get(prev + 1)) else {
            continue;
        };
        if rest.work
            || !l.work
            || l.zone.unwrap_or(0) < 2
            || l.start >= l.end
            || l.end >= s.len()
            || rest.start >= rest.end
            || rest.start.abs_diff(laps[prev - 1].end) > 1
            || rest.end.abs_diff(l.start) > 1
            || rest.end >= s.len()
            || work[i + 1..]
                .iter()
                .find_map(|w| w.lap)
                .is_some_and(|p| p <= prev + 2 || laps[p - 1].start < l.end)
        {
            continue;
        }
        let w = &mut work[i];
        let duration = w.end - w.start;
        if (0.95..=1.05).contains(&((s.time[l.end] - s.time[l.start]) / duration))
            && s.time[rest.end] - s.time[rest.start] <= duration * 2.
        {
            w.lap = Some(prev + 2);
            w.start = s.time[l.start] - s.time[0];
            w.end = s.time[l.end] - s.time[0];
            w.confidence = "check";
        }
    }
    if !pins.is_empty() || matched(windows) {
        windows.retain(|w| w.work);
        for w in windows.iter_mut().filter(|w| w.lap.is_none()) {
            w.end = w.start;
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Score {
    value: f64,
    last: Option<(usize, f64)>,
}

fn auto(
    work: &mut [&mut Window],
    laps: &[Lap],
    s: &Streams,
    indices: std::ops::Range<usize>,
    bounds: std::ops::Range<usize>,
    shift: f64,
) {
    let mut end = bounds.start;
    let found: Vec<_> = indices
        .filter_map(|i| {
            let l = &laps[i];
            if !l.work
                || l.zone.unwrap_or(0) < 3
                || l.start < end
                || l.start >= l.end
                || l.end > bounds.end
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
    // A complete set can start late. Check each gap independently
    // so extra recovery time does not accumulate across the workout.
    let consistent = i == j
        && i >= 2
        && work
            .iter()
            .zip(&found)
            .enumerate()
            .all(|(r, (w, &(_, start, end)))| {
                let duration = w.end - w.start;
                let gap_error = if r == 0 {
                    0.
                } else {
                    (start - found[r - 1].2) - (w.start - work[r - 1].end)
                };
                (0.75..=1.25).contains(&((end - start) / duration))
                    && gap_error.abs() <= 0.75 * duration
            });
    let offset = if consistent {
        found[0].1 - work[0].start
    } else {
        shift
    };
    let width = j + 1;
    let mut actions = vec![0u8; (i + 1) * width];
    let mut scores = vec![Score::default(); width];
    for (r, w) in work.iter().enumerate() {
        let duration = w.end - w.start;
        let mut diagonal = Score::default();
        for (c, &(_, start, end)) in found.iter().enumerate() {
            let above = scores[c + 1];
            let left = scores[c];
            let mut best = if above.value >= left.value {
                (above, 0)
            } else {
                (left, 1)
            };
            let ratio = (end - start) / duration;
            let absolute = (start - w.start - offset).abs() / duration;
            // Compare elapsed recovery with the previous matched rep.
            // Keep the full planned gap when a rep is missing.
            let relative = diagonal.last.map_or(absolute, |(prev, finish)| {
                ((start - finish) - (w.start - work[prev].end)).abs() / duration
            });
            let drift = absolute.min(relative);
            if w.confidence != "skip" && (0.75..=1.25).contains(&ratio) && drift <= 0.75 {
                let error = (ratio - 1.).abs();
                let value = diagonal.value + 2. - drift - error;
                if value > best.0.value {
                    let strong = error <= 0.1 && drift <= 0.25 && (consistent || absolute <= 0.25);
                    best = (
                        Score {
                            value,
                            last: Some((r, end)),
                        },
                        if strong { 2 } else { 3 },
                    );
                }
            }
            diagonal = above;
            scores[c + 1] = best.0;
            actions[(r + 1) * width + c + 1] = best.1;
        }
    }
    while i > 0 && j > 0 {
        match actions[i * width + j] {
            0 => i -= 1,
            1 => j -= 1,
            action => {
                i -= 1;
                j -= 1;
                let (lap, start, end) = found[j];
                let w = &mut work[i];
                w.start = start;
                w.end = end;
                w.lap = Some(lap);
                w.confidence = if action == 2 { "high" } else { "check" };
            }
        }
    }
}
pub fn matched(windows: &[Window]) -> bool {
    windows
        .iter()
        .any(|w| w.lap.is_some() || w.confidence == "skip")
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
pub fn assignments(windows: &[Window]) -> Vec<Option<usize>> {
    windows.iter().filter(|w| w.work).map(|w| w.lap).collect()
}
pub fn compare(
    buf: &mut Buffer,
    area: Rect,
    windows: &[Window],
    s: &Streams,
    selected: Option<usize>,
) {
    let aligned = matched(windows);
    let key = crate::keys::labels::MATCH;
    let title = if selected.is_some() {
        "Reps · correct lap matches".to_owned()
    } else if aligned {
        format!("Reps · matched work laps · {key} correct")
    } else {
        format!("Reps · scheduled windows from run start · {key} correct")
    };
    let block = panel(&title);
    let inner = block.inner(area);
    block.render(area, buf);
    let mut lines = vec![Line::styled(
        " #    Start     Target/km     Actual   HR avg/max    Δ/km    Lap  Match",
        Style::new().fg(MUTED).bold(),
    )];
    for (n, w) in windows.iter().filter(|w| w.work).enumerate() {
        let range = format!("{}-{}", pace(w.fast), pace(w.slow));
        let label = format!(" {:<3}  {:<9} {:<13} ", n + 1, clock_long(w.start), range);
        if aligned && w.lap.is_none() {
            lines.push(Line::from(vec![
                Span::styled(format!(" {:<3}  {:<9} {:<13} ", n + 1, "?", range), PLAN),
                Span::styled(
                    if w.confidence == "skip" {
                        "skipped manually"
                    } else {
                        "no matching lap"
                    },
                    MUTED,
                ),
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
                    "{delta:<8}{:<5}",
                    w.lap.map_or(String::new(), |n| n.to_string())
                ),
                color,
            ),
            Span::styled(
                w.confidence,
                match w.confidence {
                    "high" => EASY,
                    "check" => ORANGE,
                    "manual" => crate::ui::ACCENT,
                    _ => MUTED,
                },
            ),
        ]));
    }
    if let Some(n) = selected
        && let Some(line) = lines.get_mut(n + 1)
    {
        line.style = Style::new().bg(TINT).bold();
        line.spans[0].content.to_mut().replace_range(..1, "▶");
    }
    Paragraph::new(lines).render(inner, buf);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slower_rep_after_a_recorded_long_recovery_needs_review() {
        let report = crate::detail::tests::report();
        let s = crate::detail::tests::streams();
        let day = &report.calendar[3];
        let mut laps = day.runs[0].laps[..4].to_vec();
        laps[2].end = 1400;
        laps[3].start = 1400;
        laps[3].end = 1701;
        laps[3].zone = Some(2);
        let mut w = windows(&day.plans[0].steps, &report.zones, &s);
        align(&mut w, &laps, &s, &Default::default());
        assert_eq!(assignments(&w), [Some(2), Some(4), None, None]);
        assert_eq!(w[1].confidence, "check");
    }
    #[test]
    fn recovery_drift_and_missing_reps_preserve_order() {
        let report = crate::detail::tests::report();
        let s = crate::detail::tests::streams();
        let day = &report.calendar[3];
        let mut laps = day.runs[0].laps.clone();
        for (i, l) in laps.iter_mut().skip(1).step_by(2).take(4).enumerate() {
            l.start += i * 100;
            l.end += i * 100;
        }
        let mut w = windows(&day.plans[0].steps, &report.zones, &s);
        align(&mut w, &laps, &s, &Default::default());
        assert_eq!(assignments(&w), [Some(2), Some(4), Some(6), Some(8)]);
        assert_eq!(w[0].confidence, "high");
        assert_eq!(w[3].confidence, "check");
        laps[3].work = false;
        let mut w = windows(&day.plans[0].steps, &report.zones, &s);
        align(&mut w, &laps, &s, &Default::default());
        assert_eq!(assignments(&w), [Some(2), None, Some(6), Some(8)]);
        let mut w = windows(&day.plans[0].steps, &report.zones, &s);
        align(&mut w, &laps, &s, &[(1, 4), (2, 0)].into());
        assert_eq!(assignments(&w), [Some(2), Some(4), None, Some(8)]);
    }
    #[test]
    fn shifted_reps_keep_their_lap_numbers() {
        let report = crate::detail::tests::report();
        let s = crate::detail::tests::streams();
        let day = &report.calendar[3];
        let mut w = windows(&day.plans[0].steps, &report.zones, &s);
        let mut laps = day.runs[0].laps.clone();
        laps[1].start += 60;
        align(&mut w, &laps[..6], &s, &Default::default());
        assert_eq!(
            w.iter().map(|w| w.lap).collect::<Vec<_>>(),
            [Some(2), Some(4), Some(6), None]
        );
        let mut w = windows(&day.plans[0].steps, &report.zones, &s);
        align(&mut w, &laps, &s, &Default::default());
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
        align(&mut w, &laps, &s, &Default::default());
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
        align(&mut w, &laps, &s, &Default::default());
        assert_eq!(
            w.iter().map(|w| w.lap).collect::<Vec<_>>(),
            [Some(2), None, Some(6), Some(8)]
        );
        let area = Rect::new(0, 0, 80, 7);
        let mut buf = Buffer::empty(area);
        compare(&mut buf, area, &w, &s, None);
        assert!(crate::ui::text(&buf, false).contains("no matching lap"));
        let mut w = windows(&day.plans[0].steps, &report.zones, &s);
        align(&mut w, &laps[..1], &s, &Default::default());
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
        compare(&mut buf, area, &w, &s, None);
        let text = crate::ui::text(&buf, false);
        assert!(
            text.contains("5:33") && text.contains("158 / 158") && text.contains("-11s"),
            "{text}"
        );
    }
}
