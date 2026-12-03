use std::io;

use ratatui::{
    Frame,
    crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};

use crate::{
    data::Report,
    ui::{self, ACTUAL, PANEL_NAMES},
};

#[derive(Default)]
struct View {
    focus: usize,
    day: usize,
    dashboard_top: u16,
    height: u16,
    reveal: bool,
    zoom: Option<Zoom>,
}

struct Zoom {
    start: usize,
    len: usize,
    top: u16,
}

impl View {
    fn new(report: &Report) -> Self {
        Self {
            day: report.today_index.unwrap_or(0),
            ..Self::default()
        }
    }

    fn press(&mut self, key: KeyEvent, report: &Report) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            match key.code {
                KeyCode::Char('c') => return false,
                KeyCode::Char('d' | 'u') => {
                    let top = self
                        .zoom
                        .as_mut()
                        .map_or(&mut self.dashboard_top, |z| &mut z.top);
                    let step = (self.height / 2).max(1);
                    *top = if key.code == KeyCode::Char('d') {
                        top.saturating_add(step)
                    } else {
                        top.saturating_sub(step)
                    };
                }
                _ => {}
            }
            return true;
        }
        let code = match key.code {
            KeyCode::Left => KeyCode::Char('h'),
            KeyCode::Right => KeyCode::Char('l'),
            KeyCode::Up => KeyCode::Char('k'),
            KeyCode::Down => KeyCode::Char('j'),
            other => other,
        };
        match code {
            KeyCode::Char('j' | 'k') => {
                self.step(code == KeyCode::Char('j'), true, report);
                self.reveal = self.focus == 0;
            }
            KeyCode::Char('h' | 'l') if self.zoom.is_some() => {
                self.step(code == KeyCode::Char('l'), self.focus < 3, report)
            }
            KeyCode::Char('h' | 'l') | KeyCode::Tab | KeyCode::BackTab => {
                let forward = !matches!(code, KeyCode::Char('h') | KeyCode::BackTab)
                    && !key.modifiers.contains(KeyModifiers::SHIFT);
                let first = usize::from(self.zoom.is_some());
                let count = PANEL_NAMES.len() - first;
                self.focus =
                    first + (self.focus - first + if forward { 1 } else { count - 1 }) % count;
                if let Some(zoom) = &mut self.zoom {
                    zoom.top = 0;
                }
                self.reveal = true;
            }
            KeyCode::Enter if self.focus != 0 && self.zoom.is_none() => {
                let len = report.weeks.len().div_ceil(2);
                let start = (self.day / 7)
                    .saturating_sub(len / 2)
                    .min(report.weeks.len() - len);
                self.zoom = Some(Zoom { start, len, top: 0 });
            }
            KeyCode::Esc | KeyCode::Char('q') => {
                if self.zoom.take().is_none() {
                    return false;
                }
                self.reveal = true;
            }
            _ => {}
        }
        true
    }

    fn step(&mut self, forward: bool, weekly: bool, report: &Report) {
        let step = |i: usize, len: usize| {
            if forward {
                (i + 1).min(len - 1)
            } else {
                i.saturating_sub(1)
            }
        };
        if weekly {
            self.select_week(step(self.day / 7, report.weeks.len()), report);
        } else {
            self.day = step(self.day, report.days.len());
        }
        if let Some(zoom) = &mut self.zoom {
            let week = self.day / 7;
            zoom.start = zoom
                .start
                .min(week)
                .max((week + 1).saturating_sub(zoom.len));
        }
    }

    fn select_week(&mut self, week: usize, report: &Report) {
        let start = week * 7;
        self.day = start
            + report.days[start..start + 7]
                .iter()
                .rposition(Option::is_some)
                .unwrap_or(6);
    }

    fn draw(&mut self, frame: &mut Frame<'_>, report: &Report, color: bool) {
        let area = frame.area();
        if area.width < 30 || area.height < 5 {
            frame.render_widget(Paragraph::new("Widen terminal · q quit"), area);
            return;
        }
        let footer = if area.width < 76 {
            3
        } else if area.width < 104 {
            2
        } else {
            1
        };
        let height = area.height - footer;
        self.height = height;
        let width = area.width.min(240);
        let (source, top, label, help) = if let Some(zoom) = &mut self.zoom {
            let window = report.window(zoom.start, zoom.len);
            let end = window.weeks.last().unwrap().start + chrono::Days::new(6);
            let label = format!(
                " {}  {}–{} ",
                PANEL_NAMES[self.focus],
                window.weeks[0].start.format("%m-%d"),
                end.format("%m-%d")
            );
            let source = ui::zoom(
                &window,
                self.focus,
                width,
                height,
                self.day - zoom.start * 7,
            );
            zoom.top = zoom.top.min(source.area.height.saturating_sub(height));
            (
                source,
                zoom.top,
                label,
                " h/l pan · j/k weeks · Tab/⇧Tab panels · Ctrl-D/U scroll · q/Esc back",
            )
        } else {
            let (mut source, panels) = ui::dashboard(report, width, Some(self.day));
            let panel = panels[self.focus];
            for x in panel.x..panel.right() {
                for y in [panel.y, panel.bottom() - 1] {
                    source[(x, y)].set_style(Style::new().fg(ACTUAL).bold());
                }
            }
            for y in panel.y + 1..panel.bottom() - 1 {
                for x in [panel.x, panel.right() - 1] {
                    source[(x, y)].set_fg(ACTUAL);
                }
            }
            if self.reveal && self.focus == 0 {
                let row = panel.y + ui::week_row(panel.width, self.day / 7);
                if row < self.dashboard_top {
                    self.dashboard_top = row;
                } else if row >= self.dashboard_top + height {
                    self.dashboard_top = row + 1 - height;
                }
            } else if self.reveal && (panel.height >= height || panel.y < self.dashboard_top) {
                self.dashboard_top = if panel.y == 1 { 0 } else { panel.y };
            } else if self.reveal && panel.bottom() > self.dashboard_top + height {
                self.dashboard_top = panel.bottom() - height;
            }
            self.dashboard_top = self
                .dashboard_top
                .min(source.area.height.saturating_sub(height));
            (
                source,
                self.dashboard_top,
                format!(" › {} ", PANEL_NAMES[self.focus]),
                " j/k weeks · h/l or Tab/⇧Tab panels · Ctrl-D/U scroll · Enter zoom · q quit",
            )
        };
        self.reveal = false;
        for y in 0..height.min(source.area.height - top) {
            for x in 0..width {
                frame.buffer_mut()[(x, y)] = source[(x, y + top)].clone();
            }
        }
        let label = Span::styled(label, Style::new().fg(ACTUAL).bold());
        let lines = if footer > 1 {
            vec![Line::from(label), Line::raw(help)]
        } else {
            vec![Line::from(vec![label, Span::raw(help)])]
        };
        frame.render_widget(
            Paragraph::new(lines).wrap(ratatui::widgets::Wrap { trim: true }),
            Rect::new(0, height, width, footer),
        );
        if !color {
            for cell in &mut frame.buffer_mut().content {
                cell.fg = Color::Reset;
                cell.bg = Color::Reset;
                cell.modifier &= Modifier::BOLD;
            }
        }
    }
}

pub fn run(report: &Report, color: bool) -> io::Result<()> {
    let result = (|| {
        let mut terminal = ratatui::try_init()?;
        let mut view = View::new(report);
        loop {
            terminal.draw(|frame| view.draw(frame, report, color))?;
            if let Event::Key(key) = event::read()?
                && key.kind != KeyEventKind::Release
                && !view.press(key, report)
            {
                break;
            }
        }
        Ok(())
    })();
    let restored = ratatui::try_restore();
    result.and(restored)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;
    use ratatui::{Terminal, backend::TestBackend};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }
    fn char_key(c: char) -> KeyEvent {
        key(KeyCode::Char(c))
    }
    fn report() -> Report {
        Report::empty(NaiveDate::from_ymd_opt(2026, 12, 3).unwrap(), 4)
    }

    #[test]
    fn weeks_and_chart_focus_move_independently() {
        let report = report();
        let mut view = View::new(&report);
        view.press(char_key('j'), &report);
        assert_eq!((view.day / 7, view.focus), (5, 0));
        view.press(char_key('k'), &report);
        view.press(char_key('l'), &report);
        view.press(key(KeyCode::Tab), &report);
        assert_eq!((view.day / 7, view.focus), (4, 2));
        view.press(key(KeyCode::BackTab), &report);
        view.press(char_key('h'), &report);
        assert_eq!(view.focus, 0);
        view.press(key(KeyCode::BackTab), &report);
        assert_eq!(view.focus, 4);
        view.press(key(KeyCode::Tab), &report);
        assert_eq!(view.focus, 0);

        view.press(key(KeyCode::Tab), &report);
        view.press(key(KeyCode::Enter), &report);
        view.press(key(KeyCode::BackTab), &report);
        let day = view.day;
        assert_eq!(view.focus, 4);
        view.press(char_key('l'), &report);
        assert_eq!(view.day, day + 1);
        for _ in 0..10 {
            view.press(char_key('j'), &report);
        }
        assert_eq!((view.day / 7, view.zoom.as_ref().unwrap().start), (8, 4));
        assert!(view.press(char_key('q'), &report));
        assert!(view.zoom.is_none());
        assert!(!view.press(char_key('q'), &report));
    }

    #[test]
    fn control_scroll_moves_half_a_page_and_survives_redraw() {
        let report = report();
        let mut view = View::new(&report);
        let mut terminal = Terminal::new(TestBackend::new(140, 25)).unwrap();
        let mut draw = |view: &mut View| {
            terminal.draw(|f| view.draw(f, &report, false)).unwrap();
        };
        draw(&mut view);
        let down = KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL);
        let up = KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL);
        view.press(down, &report);
        draw(&mut view);
        assert_eq!(view.dashboard_top, 12);
        assert_eq!((view.day, view.focus), (report.today_index.unwrap(), 0));
        view.press(up, &report);
        draw(&mut view);
        assert_eq!(view.dashboard_top, 0);
    }
}
