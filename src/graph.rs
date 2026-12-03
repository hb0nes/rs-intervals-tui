use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::Color,
    symbols::Marker,
    widgets::{Axis, Chart, Dataset, GraphType, Widget},
};
use serde::{Deserialize, Serialize};

/// How line charts draw their series.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Style {
    /// Braille dots: the finest resolution, 2x4 per cell.
    #[default]
    Braille,
    /// Quadrant blocks: solid strokes at 2x2 per cell.
    Blocks,
    /// Box-drawing lines: continuous strokes, one row of resolution.
    Lines,
}

impl Style {
    pub fn next(self) -> Self {
        match self {
            Self::Braille => Self::Blocks,
            Self::Blocks => Self::Lines,
            Self::Lines => Self::Braille,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Braille => "braille",
            Self::Blocks => "blocks",
            Self::Lines => "lines",
        }
    }
}

/// A stretch of one series in one colour.
pub struct Trace<'a> {
    pub points: &'a [(f64, f64)],
    pub color: Color,
}

/// Draws each series as a connected line. Traces of one series that share an end point join up;
/// where they overlap, the later trace's colour wins.
pub fn draw(
    buf: &mut Buffer,
    area: Rect,
    style: Style,
    x: [f64; 2],
    y: [f64; 2],
    series: &[Vec<Trace<'_>>],
) {
    if area.is_empty() {
        return;
    }
    let marker = match style {
        Style::Braille => Marker::Braille,
        Style::Blocks => Marker::Quadrant,
        Style::Lines => {
            for traces in series {
                lines(buf, area, x, y, traces);
            }
            return;
        }
    };
    let datasets = series
        .iter()
        .flatten()
        .map(|trace| {
            Dataset::default()
                .marker(marker)
                .graph_type(GraphType::Line)
                .style(trace.color)
                .data(trace.points)
        })
        .collect();
    Chart::new(datasets)
        .x_axis(Axis::default().bounds(x))
        .y_axis(Axis::default().bounds(y))
        .legend_position(None)
        .render(area, buf);
}

/// One value per column (the mean of the points in it, interpolated across empty columns),
/// joined with box-drawing steps.
fn lines(buf: &mut Buffer, area: Rect, [x0, x1]: [f64; 2], [lo, hi]: [f64; 2], traces: &[Trace]) {
    let width = usize::from(area.width);
    let column = |x: f64| {
        ((x - x0) / (x1 - x0) * (width - 1) as f64)
            .round()
            .clamp(0.0, (width - 1) as f64) as usize
    };
    let mut values: Vec<Option<(f64, Color)>> = vec![None; width];
    for trace in traces {
        let mut sums: Vec<(usize, f64, f64)> = Vec::new();
        for &(x, y) in trace.points {
            let c = column(x);
            match sums.last_mut() {
                Some(last) if last.0 == c => {
                    last.1 += y;
                    last.2 += 1.0;
                }
                _ => sums.push((c, y, 1.0)),
            }
        }
        let means: Vec<(usize, f64)> = sums.iter().map(|&(c, s, n)| (c, s / n)).collect();
        for (i, &(c, v)) in means.iter().enumerate() {
            values[c] = Some((v, trace.color));
            if let Some(&(next, w)) = means.get(i + 1) {
                for (k, slot) in values.iter_mut().enumerate().take(next).skip(c + 1) {
                    let t = (k - c) as f64 / (next - c) as f64;
                    *slot = Some((v + (w - v) * t, trace.color));
                }
            }
        }
    }
    let height = f64::from(area.height - 1);
    let row = |v: f64| ((hi - v) / (hi - lo) * height).round().clamp(0.0, height) as u16;
    let mut previous: Option<u16> = None;
    for (c, value) in values.iter().enumerate() {
        let Some((v, color)) = *value else {
            previous = None;
            continue;
        };
        let x = area.x + c as u16;
        let to = row(v);
        let mut put = |r: u16, symbol: &str| {
            buf[(x, area.y + r)].set_symbol(symbol).set_fg(color);
        };
        match previous {
            Some(from) if from > to => {
                put(from, "╯");
                (to + 1..from).for_each(|r| put(r, "│"));
                put(to, "╭");
            }
            Some(from) if from < to => {
                put(from, "╮");
                (from + 1..to).for_each(|r| put(r, "│"));
                put(to, "╰");
            }
            _ => put(to, "─"),
        }
        previous = Some(to);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(buf: &Buffer) -> Vec<String> {
        (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect()
            })
            .collect()
    }

    #[test]
    fn lines_join_columns_with_box_drawing_steps() {
        let area = Rect::new(0, 0, 6, 3);
        let mut buf = Buffer::empty(area);
        let points = [(0.0, 0.0), (1.0, 0.0), (2.0, 2.0), (3.0, 2.0), (5.0, 0.0)];
        let traces = vec![vec![Trace {
            points: &points,
            color: Color::Cyan,
        }]];
        draw(
            &mut buf,
            area,
            Style::Lines,
            [0.0, 5.0],
            [0.0, 2.0],
            &traces,
        );
        assert_eq!(rows(&buf), ["  ╭─╮ ", "  │ ╰╮", "──╯  ╰"]);
        assert!(buf.content.iter().all(|c| c.bg == Color::Reset));
    }

    #[test]
    fn later_traces_colour_their_columns_and_gaps_stay_open() {
        let area = Rect::new(0, 0, 7, 1);
        let mut buf = Buffer::empty(area);
        let (a, b, c) = (
            [(0.0, 1.0), (2.0, 1.0)],
            [(2.0, 1.0), (3.0, 1.0)],
            [(5.0, 1.0), (6.0, 1.0)],
        );
        let traces = vec![vec![
            Trace {
                points: &a,
                color: Color::Cyan,
            },
            Trace {
                points: &b,
                color: Color::Red,
            },
            Trace {
                points: &c,
                color: Color::Cyan,
            },
        ]];
        draw(
            &mut buf,
            area,
            Style::Lines,
            [0.0, 6.0],
            [0.0, 2.0],
            &traces,
        );
        assert_eq!(rows(&buf), ["──── ──"]);
        let colors: Vec<_> = (0..7).map(|x| buf[(x, 0)].fg).collect();
        assert_eq!(&colors[1..4], [Color::Cyan, Color::Red, Color::Red]);
    }

    #[test]
    fn style_cycles_and_round_trips_through_json() {
        let mut style = Style::default();
        for name in ["blocks", "lines", "braille"] {
            style = style.next();
            assert_eq!(style.name(), name);
            assert_eq!(
                serde_json::to_string(&style).unwrap(),
                format!("\"{name}\"")
            );
        }
    }
}
