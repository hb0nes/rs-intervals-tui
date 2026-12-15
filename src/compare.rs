//! Compare independent weeks and sources using the same totals as the dashboard.
use crate::{
    data::{Session, Totals},
    draft::Mark,
    interactive::View,
    keys::{self, labels::*},
    planner::{Mode, letter},
    sheet,
    ui::{self, ACCENT, ACTUAL, EASY, HARD, MUTED, PLAN, TINT},
};
use ratatui::{
    buffer::Buffer,
    crossterm::event::KeyEvent,
    layout::Rect,
    style::Style,
    text::Line,
    widgets::{Paragraph, Widget},
};

#[derive(Clone, Copy, PartialEq)]
enum Source {
    Plan,
    Actual,
    Outlook,
}
impl Source {
    fn next(self) -> Self {
        match self {
            Self::Plan => Self::Actual,
            Self::Actual => Self::Outlook,
            Self::Outlook => Self::Plan,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Plan => "Plan",
            Self::Actual => "Actual",
            Self::Outlook => "Outlook",
        }
    }
}

#[derive(Clone, Copy)]
struct Column {
    week: usize,
    source: Source,
}
impl Column {
    fn sessions(self, v: &View, day: usize) -> Vec<&Session> {
        let i = self.week * 7 + day;
        let d = &v.report.calendar[i];
        let mut rows = vec![];
        if self.source != Source::Plan {
            rows.extend(d.runs.iter().map(|r| &r.session));
        }
        for p in &d.plans {
            if p.mark != Mark::Deleted
                && (self.source == Source::Plan
                    || self.source == Source::Outlook
                        && !p.locked
                        && v.report.today_index.is_none_or(|today| i >= today))
            {
                rows.push(&p.session);
            }
        }
        rows
    }

    fn totals(self, v: &View) -> Totals {
        let w = &v.report.weeks[self.week];
        if self.source == Source::Plan {
            return w.plan.clone();
        }
        let mut t = w.actual.clone();
        if self.source == Source::Outlook {
            for day in 0..7 {
                let d = &v.report.calendar[self.week * 7 + day];
                for session in self.sessions(v, day).into_iter().skip(d.runs.len()) {
                    t.add(
                        (session.secs, session.km * 1000., session.load),
                        session
                            .profile
                            .iter()
                            .filter(|(_, z)| *z > 0)
                            .map(|(s, z)| (*z <= 2, *s)),
                    );
                    t.partial |= session.load.is_none();
                }
            }
        }
        t
    }
}
pub struct Compare {
    cols: [Column; 2],
    side: usize,
}
impl View {
    pub fn compare(&mut self) {
        let (first, last) = self.span();
        let right = last / 7;
        let left = if first / 7 != right {
            first / 7
        } else {
            right.saturating_sub(1)
        };
        self.mode = Mode::Compare(Compare {
            cols: [
                Column {
                    week: left,
                    source: Source::Plan,
                },
                Column {
                    week: right,
                    source: if left == right {
                        Source::Actual
                    } else {
                        Source::Plan
                    },
                },
            ],
            side: 1,
        });
    }
    pub fn press_compare(&mut self, key: KeyEvent) {
        let Mode::Compare(c) = &mut self.mode else {
            return;
        };
        let n = self.report.weeks.len();
        let col = &mut c.cols[c.side];
        match letter(key.code) {
            keys::BACK | keys::CLOSE => self.mode = Mode::Normal,
            _ if STOP.matches(key) => self.mode = Mode::Normal,
            keys::LEFT | keys::RIGHT => c.side ^= 1,
            keys::ROW_DOWN => col.week = (col.week + 1) % n,
            keys::ROW_UP => col.week = (col.week + n - 1) % n,
            keys::TOGGLE_DAY => col.source = col.source.next(),
            keys::OPEN => {
                let week = col.week;
                self.mode = Mode::Normal;
                self.selection = None;
                self.select_week(week);
                self.show();
            }
            _ => {}
        }
    }
}

impl Compare {
    pub fn footer(&self) -> String {
        if self.cols.iter().any(|c| c.source == Source::Outlook) {
            " Outlook = completed runs + upcoming unpaired plans".into()
        } else {
            format!(" {TOGGLE_DAY} cycle Plan / Actual / Outlook · {OPEN} go to week")
        }
    }
    pub fn draw(&self, v: &View, buf: &mut Buffer, area: Rect) {
        let keys = format!(
            "{LEFT}/{RIGHT} side · {ROW_DOWN}/{ROW_UP} week · {TOGGLE_DAY} source · {OPEN} open · {BACK} back"
        );
        let inner = sheet::frame(buf, area, ("Compare weeks", &keys), 18);
        let label = inner.width.min(if inner.width >= 56 { 12 } else { 8 });
        let width = (inner.width - label) / 2;
        if width < 5 {
            return;
        }
        let put = |buf: &mut Buffer, y: u16, x: u16, w: u16, text: String, style: Style| {
            if y >= inner.height {
                return;
            }
            let r = Rect::new(inner.x + x, inner.y + y, w, 1);
            Paragraph::new(Line::styled(text, style)).render(r, buf);
        };
        let totals = self.cols.map(|col| col.totals(v));
        let measures = |t: &Totals| [t.load, t.km, t.hours, t.easy, t.hard];
        let bars = totals.each_ref().map(measures);
        for (i, col) in self.cols.iter().enumerate() {
            let x = label + width * i as u16;
            let t = &totals[i];
            let start = v.report.weeks[col.week].start;
            let active = i == self.side;
            let header = format!(
                "{} {} · {}",
                if active { "▶" } else { " " },
                start.format("%d %b"),
                col.source.label()
            );
            let style = if active {
                Style::new().fg(ACCENT).bg(TINT).bold()
            } else {
                Style::new().fg(PLAN).bold()
            };
            put(buf, 0, x, width, header, style);
            let share = t.easy_share().map_or_else(
                || "?".into(),
                |p| format!("{:.0}% / {:.0}%", p.round(), 100. - p.round()),
            );
            let form =
                crate::impact::sunday(&v.report, col.week).map_or_else(|| "?".into(), ui::signed);
            for (row, (title, value, color)) in [
                ("Load", t.show_load(), PLAN),
                ("Distance", format!("{:.1} km", t.km), ACTUAL),
                ("Time", crate::days::clock(t.hours * 3600.), PLAN),
                ("Easy", format!("{:.0}m", t.easy), EASY),
                ("Hard", format!("{:.0}m", t.hard), HARD),
                ("E / H", share, EASY),
                ("Sun Form", form, ACTUAL),
            ]
            .into_iter()
            .enumerate()
            {
                let y = row as u16 + 1;
                if i == 0 {
                    put(buf, y, 1, label - 1, title.into(), Style::new().fg(MUTED));
                }
                put(
                    buf,
                    y,
                    x + 1,
                    width - 1,
                    value,
                    Style::new().fg(color).bold(),
                );
                if width >= 23 && row < 5 {
                    let n = (width - 14).min(16);
                    let largest = bars[0][row].max(bars[1][row]);
                    if largest > 0. {
                        let amount = (f64::from(n) * bars[i][row] / largest).round() as usize;
                        put(
                            buf,
                            y,
                            x + 12,
                            n,
                            "·".repeat(n.into()),
                            Style::new().fg(MUTED),
                        );
                        put(
                            buf,
                            y,
                            x + 12,
                            n,
                            "━".repeat(amount),
                            Style::new().fg(color),
                        );
                    }
                }
            }
            for day in 0..7 {
                let y = if inner.height >= 16 { 9 } else { 8 } + day as u16;
                if i == 0 {
                    put(
                        buf,
                        y,
                        1,
                        label - 1,
                        v.report.date(col.week * 7 + day).format("%a").to_string(),
                        Style::new().fg(MUTED),
                    );
                }
                let rows = col.sessions(v, day);
                let name = match rows.as_slice() {
                    [] => "Rest".into(),
                    [one] => one.name.clone(),
                    many => format!(
                        "{} runs · {}",
                        many.len(),
                        crate::days::clock(many.iter().map(|s| s.secs).sum())
                    ),
                };
                put(
                    buf,
                    y,
                    x + 1,
                    width - 2,
                    name,
                    Style::new().fg(if rows.is_empty() {
                        MUTED
                    } else if col.source == Source::Actual {
                        ACTUAL
                    } else {
                        EASY
                    }),
                );
            }
        }
    }
}
