use std::{collections::HashMap, io, sync::mpsc, thread, time::Duration};

use chrono::Local;

use ratatui::{
    Frame,
    buffer::Buffer,
    crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};

use crate::{
    data::{Report, Streams},
    detail::{self, Cursor, Load},
    settings::Settings,
    ui::{self, ACCENT, DAYS, PANEL_NAMES},
};

/// What the next dashboard draw scrolls into view.
#[derive(Clone, Copy, PartialEq)]
enum Reveal {
    Panel,
    Week,
}

/// Refetching the whole report in the background.
#[derive(Default, PartialEq)]
enum Refresh {
    #[default]
    Idle,
    Requested,
    Running,
    Failed(String),
}

#[derive(Default)]
struct View {
    focus: usize,
    day: usize,
    dashboard_top: u16,
    height: u16,
    reveal: Option<Reveal>,
    settings: Settings,
    zoom: Option<Zoom>,
    detail: Option<Detail>,
    /// Cards per row in the Days panel, from the last draw.
    columns: usize,
    refresh: Refresh,
}

struct Zoom {
    start: usize,
    len: usize,
    top: u16,
}

struct Detail {
    day: usize,
    pair: usize,
    cursor: Cursor,
    top: u16,
    frame: detail::Frame,
}

impl View {
    fn new(report: &Report, settings: Settings) -> Self {
        Self {
            day: report.today_index.unwrap_or(0),
            settings,
            ..Self::default()
        }
    }

    fn press(&mut self, key: KeyEvent, report: &Report) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            match key.code {
                KeyCode::Char('c') => return false,
                KeyCode::Char('d' | 'u') => {
                    let top = match (&mut self.detail, &mut self.zoom) {
                        (Some(detail), _) => &mut detail.top,
                        (None, Some(zoom)) => &mut zoom.top,
                        (None, None) => &mut self.dashboard_top,
                    };
                    let step = (self.height / 2).max(1);
                    *top = if key.code == KeyCode::Char('d') {
                        top.saturating_add(step)
                    } else {
                        top.saturating_sub(step)
                    };
                }
                KeyCode::Char('g') => self.settings.graph = self.settings.graph.next(),
                KeyCode::Char('t') => self.settings.theme = self.settings.theme.next(),
                KeyCode::Char('o') if self.detail.is_none() && self.zoom.is_none() => {
                    self.settings.cards = !self.settings.cards;
                    self.reveal = Some(Reveal::Panel);
                }
                _ => {}
            }
            return true;
        }
        if matches!(key.code, KeyCode::Char('r' | 'R')) {
            if self.refresh != Refresh::Running {
                self.refresh = Refresh::Requested;
            }
            return true;
        }
        if self.detail.is_some() {
            self.press_detail(key, report);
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
            KeyCode::Tab | KeyCode::BackTab => {
                let forward = code == KeyCode::Tab && !key.modifiers.contains(KeyModifiers::SHIFT);
                let first = if self.zoom.is_some() { DAYS + 1 } else { 0 };
                let count = PANEL_NAMES.len() - first;
                self.focus =
                    first + (self.focus - first + if forward { 1 } else { count - 1 }) % count;
                if let Some(zoom) = &mut self.zoom {
                    zoom.top = 0;
                }
                self.reveal = Some(Reveal::Panel);
            }
            KeyCode::Char(c @ ('h' | 'j' | 'k' | 'l' | 'H' | 'L')) => self.navigate(c, report),
            KeyCode::Enter if self.focus == 0 && self.zoom.is_none() => {
                self.focus = DAYS;
                self.reveal = Some(Reveal::Panel);
            }
            KeyCode::Enter if self.focus == DAYS && self.zoom.is_none() => {
                self.detail = Some(Detail {
                    day: self.day,
                    pair: 0,
                    cursor: Cursor::default(),
                    top: 0,
                    frame: detail::Frame::default(),
                });
            }
            KeyCode::Enter if self.focus > DAYS && self.zoom.is_none() => {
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
                self.reveal = Some(Reveal::Panel);
            }
            _ => {}
        }
        true
    }

    fn press_detail(&mut self, key: KeyEvent, report: &Report) {
        let Some(detail) = &mut self.detail else {
            return;
        };
        let (run, _) = detail::pair_of(report, detail.day, detail.pair);
        let laps = run.map_or(&[][..], |r| &r.laps);
        let last = detail.frame.samples.saturating_sub(1);
        let column = (detail.frame.samples / usize::from(detail.frame.graph.max(1))).max(1);
        let cursor = &mut detail.cursor;
        let mut close = false;
        match key.code {
            KeyCode::Char('q') => close = true,
            KeyCode::Esc if cursor.span().is_none() => close = true,
            KeyCode::Esc => {
                *cursor = Cursor {
                    at: cursor.at,
                    ..Cursor::default()
                }
            }
            KeyCode::Char('h') | KeyCode::Left => cursor.at = cursor.at.saturating_sub(column),
            KeyCode::Char('l') | KeyCode::Right => cursor.at = (cursor.at + column).min(last),
            KeyCode::Char('H') => cursor.at = cursor.at.saturating_sub(10 * column),
            KeyCode::Char('L') => cursor.at = (cursor.at + 10 * column).min(last),
            KeyCode::Char('0' | 'g') | KeyCode::Home => cursor.at = 0,
            KeyCode::Char('$' | 'G') | KeyCode::End => cursor.at = last,
            KeyCode::Char(' ') => {
                cursor.lap = None;
                match cursor.mark.take() {
                    Some(mark) => cursor.range = Some((mark.min(cursor.at), mark.max(cursor.at))),
                    None => {
                        cursor.mark = Some(cursor.at);
                        cursor.range = None;
                    }
                }
            }
            KeyCode::Char('j' | 'k') | KeyCode::Down | KeyCode::Up if !laps.is_empty() => {
                let forward = matches!(key.code, KeyCode::Char('j') | KeyCode::Down);
                let n = match cursor.lap {
                    None if forward => 0,
                    None => laps.len() - 1,
                    Some(n) if forward => (n + 1).min(laps.len() - 1),
                    Some(n) => n.saturating_sub(1),
                };
                *cursor = Cursor {
                    at: laps[n].start,
                    mark: None,
                    range: Some((laps[n].start, laps[n].end)),
                    lap: Some(n),
                };
            }
            KeyCode::Tab | KeyCode::BackTab => {
                let count = report.calendar[detail.day].pairs().len().max(1);
                let forward =
                    key.code == KeyCode::Tab && !key.modifiers.contains(KeyModifiers::SHIFT);
                detail.pair = (detail.pair + if forward { 1 } else { count - 1 }) % count;
                detail.cursor = Cursor::default();
                detail.top = 0;
            }
            _ => {}
        }
        if close {
            self.detail = None;
            self.reveal = Some(Reveal::Panel);
        }
    }

    /// hjkl move through what the focused panel lays out: weeks down the overview, days in the
    /// Days panel, weeks across the bar charts and days (H/L weeks) across the line charts.
    fn navigate(&mut self, c: char, report: &Report) {
        let weekly_chart = matches!(self.focus, 2 | 3);
        if self.zoom.is_some() {
            match c {
                'h' | 'l' => self.step(c == 'l', weekly_chart, report),
                'H' | 'L' => self.step(c == 'L', true, report),
                _ => {}
            }
            return;
        }
        let weeks = report.weeks.len();
        let week = self.day / 7;
        let wrap =
            |i: usize, forward: bool, len: usize| (i + if forward { 1 } else { len - 1 }) % len;
        match (self.focus, c) {
            (0, 'j' | 'k') => {
                self.select_week(wrap(week, c == 'j', weeks), report);
                self.reveal = Some(Reveal::Week);
            }
            (DAYS, _) => {
                let cols = if self.settings.cards { self.columns } else { 1 };
                self.day = week * 7 + crate::days::step(self.day % 7, c.to_ascii_lowercase(), cols);
                self.reveal = Some(Reveal::Panel);
            }
            (2 | 3, 'h' | 'l' | 'H' | 'L') => {
                let forward = c.eq_ignore_ascii_case(&'l');
                self.select_week(wrap(week, forward, weeks), report);
            }
            (_, 'h' | 'l') if !weekly_chart && self.focus > DAYS => {
                self.day = wrap(self.day, c == 'l', report.days.len());
            }
            (_, 'H' | 'L') if self.focus > DAYS => {
                self.select_week(wrap(week, c == 'L', weeks), report);
            }
            _ => {}
        }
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
            let week = step(self.day / 7, report.weeks.len());
            if week != self.day / 7 {
                self.select_week(week, report);
            }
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

    /// Lands on today in the current week, Monday in any other.
    fn select_week(&mut self, week: usize, report: &Report) {
        self.day = report
            .today_index
            .filter(|today| today / 7 == week)
            .unwrap_or(week * 7);
    }

    /// Keeps the view on the same dates when a refreshed report starts `shift` days later,
    /// as it does once a new week begins.
    fn rebase(&mut self, shift: i64, report: &Report) {
        let days = report.days.len();
        let moved = |day: usize| {
            usize::try_from(day as i64 - shift)
                .ok()
                .filter(|&d| d < days)
        };
        self.day = moved(self.day).or(report.today_index).unwrap_or(0);
        self.detail = self.detail.take().and_then(|mut detail| {
            detail.day = moved(detail.day)?;
            Some(detail)
        });
        if let Some(zoom) = &mut self.zoom {
            let start = zoom.start as i64 - shift / 7;
            zoom.start = start.clamp(0, (report.weeks.len() - zoom.len) as i64) as usize;
        }
    }

    /// Activities whose streams should be on hand: the open day, or the day picked in the Days panel.
    fn wanted(&self, report: &Report) -> Vec<String> {
        let day = match &self.detail {
            Some(detail) => detail.day,
            None if self.focus == DAYS && self.zoom.is_none() => self.day,
            None => return Vec::new(),
        };
        report.calendar[day]
            .runs
            .iter()
            .map(|r| r.session.id.clone())
            .collect()
    }

    fn draw(
        &mut self,
        frame: &mut Frame<'_>,
        report: &Report,
        streams: &HashMap<String, Load>,
        color: bool,
    ) {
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
        let (source, top, label, help): (Buffer, u16, String, &str) = if let Some(open) =
            &mut self.detail
        {
            let (run, plan) = detail::pair_of(report, open.day, open.pair);
            let load = run.and_then(|r| streams.get(&r.session.id));
            let (source, info) = detail::render(
                report,
                open.day,
                open.pair,
                &open.cursor,
                load,
                self.settings.graph,
                (width, height),
            );
            open.frame = info;
            if info.samples > 0 {
                open.cursor.at = open.cursor.at.min(info.samples - 1);
            }
            open.top = open.top.min(source.area.height.saturating_sub(height));
            let name = run
                .map(|r| &r.session)
                .or(plan.map(|p| &p.session))
                .map_or("Rest", |s| s.name.as_str());
            (
                source,
                open.top,
                format!(" › {} · {name} ", report.date(open.day).format("%a %d %b")),
                " h/l move · H/L jump · Space mark · j/k laps · Tab session · Esc clear · q back",
            )
        } else if let Some(zoom) = &mut self.zoom {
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
                (width, height),
                self.day - zoom.start * 7,
                &self.settings,
            );
            zoom.top = zoom.top.min(source.area.height.saturating_sub(height));
            (
                source,
                zoom.top,
                label,
                " h/l pan · H/L weeks · Tab/⇧Tab panels · Ctrl-D/U scroll · q/Esc back",
            )
        } else {
            let (mut source, panels) = ui::dashboard(report, width, Some(self.day), &self.settings);
            self.columns = crate::days::columns(panels[DAYS].width);
            let panel = panels[self.focus];
            for x in panel.x..panel.right() {
                for y in [panel.y, panel.bottom() - 1] {
                    source[(x, y)].set_style(Style::new().fg(ACCENT).bold());
                }
            }
            for y in panel.y + 1..panel.bottom() - 1 {
                for x in [panel.x, panel.right() - 1] {
                    source[(x, y)].set_fg(ACCENT);
                }
            }
            // Panels in the first row take the page to its top; others scroll just into view.
            let top = &mut self.dashboard_top;
            match self.reveal {
                Some(Reveal::Week) => {
                    let row = panel.y + ui::week_row(panel.width, self.day / 7);
                    if row < *top {
                        *top = if row < height { 0 } else { row };
                    } else if row >= *top + height {
                        *top = row + 1 - height;
                    }
                }
                Some(Reveal::Panel) if panel.y <= 1 => *top = 0,
                Some(Reveal::Panel) if panel.height >= height || panel.y < *top => *top = panel.y,
                Some(Reveal::Panel) if panel.bottom() > *top + height => {
                    *top = panel.bottom() - height
                }
                _ => {}
            }
            self.dashboard_top = self
                .dashboard_top
                .min(source.area.height.saturating_sub(height));
            let help = match self.focus {
                0 => {
                    " j/k weeks · Enter days · Tab/⇧Tab panels · Ctrl-O rows/cards · Ctrl-D/U scroll · q quit"
                }
                DAYS => {
                    " hjkl days · Enter open day · Tab/⇧Tab panels · Ctrl-O rows/cards · Ctrl-D/U scroll · q quit"
                }
                2 | 3 => {
                    " h/l weeks · Enter zoom · Tab/⇧Tab panels · Ctrl-O rows/cards · Ctrl-D/U scroll · q quit"
                }
                _ => {
                    " h/l days · H/L weeks · Enter zoom · Tab/⇧Tab panels · Ctrl-O rows/cards · Ctrl-D/U scroll · q quit"
                }
            };
            (
                source,
                self.dashboard_top,
                format!(" › {} ", PANEL_NAMES[self.focus]),
                help,
            )
        };
        self.reveal = None;
        for y in 0..height.min(source.area.height - top) {
            for x in 0..width {
                frame.buffer_mut()[(x, y)] = source[(x, y + top)].clone();
            }
        }
        let label = Span::styled(label, Style::new().fg(ACCENT).bold());
        let refresh = match &self.refresh {
            Refresh::Idle => "R refresh".to_string(),
            Refresh::Requested | Refresh::Running => "R refreshing…".to_string(),
            Refresh::Failed(err) => format!("R refresh failed: {err}"),
        };
        let help = format!(
            "{help} · {refresh} · Ctrl-G graphs: {} · Ctrl-T theme: {}",
            self.settings.graph.name(),
            self.settings.theme.name()
        );
        let lines = if footer > 1 {
            vec![Line::from(label), Line::raw(help)]
        } else {
            vec![Line::from(vec![label, Span::raw(help)])]
        };
        frame.render_widget(
            Paragraph::new(lines).wrap(ratatui::widgets::Wrap { trim: true }),
            Rect::new(0, height, width, footer),
        );
        self.settings.theme.apply(frame.buffer_mut());
        if !color {
            for cell in &mut frame.buffer_mut().content {
                cell.fg = Color::Reset;
                cell.bg = Color::Reset;
                cell.modifier &= Modifier::BOLD;
            }
        }
    }
}

pub fn run(mut report: Report, color: bool) -> io::Result<()> {
    let result = (|| {
        let mut terminal = ratatui::try_init()?;
        let mut view = View::new(&report, Settings::load());
        let mut streams: HashMap<String, Load> = HashMap::new();
        let (sender, receiver) = mpsc::channel();
        let (refreshed_tx, refreshed) = mpsc::channel();
        let mut dirty = true;
        loop {
            if view.refresh == Refresh::Requested {
                view.refresh = Refresh::Running;
                let weeks = report.weeks.len() / 2;
                let sender = refreshed_tx.clone();
                thread::spawn(move || {
                    let result = Report::load(Local::now().date_naive(), weeks);
                    let _ = sender.send(result.map_err(|err| format!("{err:#}")));
                });
            }
            if let Ok(result) = refreshed.try_recv() {
                match result {
                    Ok(fresh) => {
                        let shift = (fresh.weeks[0].start - report.weeks[0].start).num_days();
                        report = fresh;
                        view.rebase(shift, &report);
                        streams.clear();
                        view.refresh = Refresh::Idle;
                    }
                    Err(err) => view.refresh = Refresh::Failed(err),
                }
                dirty = true;
            }
            for id in view.wanted(&report) {
                if !streams.contains_key(&id) {
                    streams.insert(id.clone(), Load::Pending);
                    let sender = sender.clone();
                    thread::spawn(move || {
                        let result = Streams::load(&id).map_err(|err| format!("{err:#}"));
                        let _ = sender.send((id, result));
                    });
                }
            }
            while let Ok((id, result)) = receiver.try_recv() {
                streams.insert(id, result.map_or_else(Load::Failed, Load::Ready));
                dirty = true;
            }
            if dirty {
                terminal.draw(|frame| view.draw(frame, &report, &streams, color))?;
                dirty = false;
            }
            if !event::poll(Duration::from_millis(100))? {
                continue;
            }
            match event::read()? {
                Event::Key(key) if key.kind != KeyEventKind::Release => {
                    let opening = view.detail.is_none();
                    let before = view.settings;
                    if !view.press(key, &report) {
                        break;
                    }
                    if view.settings != before {
                        // Unsaved, the choice still holds for this session.
                        let _ = view.settings.save();
                    }
                    if opening && view.detail.is_some() {
                        streams.retain(|_, load| !matches!(load, Load::Failed(_)));
                    }
                    dirty = true;
                }
                Event::Resize(..) => dirty = true,
                _ => {}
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
    fn refresh_runs_once_at_a_time_and_keeps_the_selected_date() {
        let report = report();
        let mut view = View::new(&report, Settings::default());
        view.focus = DAYS;
        view.press(key(KeyCode::Enter), &report);
        assert!(view.press(char_key('R'), &report));
        assert!(view.refresh == Refresh::Requested);
        view.refresh = Refresh::Running;
        view.press(char_key('r'), &report);
        assert!(
            view.refresh == Refresh::Running,
            "no second fetch while one runs"
        );
        assert!(view.detail.is_some(), "R works inside an open day");
        let day = view.day;
        view.rebase(7, &report);
        assert_eq!(
            view.day,
            day - 7,
            "a week later the same date sits a week earlier"
        );
        assert_eq!(view.detail.as_ref().map(|d| d.day), Some(day - 7));
        view.rebase(7 * 20, &report);
        assert_eq!(view.day, report.today_index.unwrap());
        assert!(view.detail.is_none(), "a day that left the window closes");
    }

    #[test]
    fn keys_move_spatially_and_wrap() {
        let report = report();
        let mut view = View::new(&report, Settings::default());
        let today = report.today_index.unwrap();
        let press = |view: &mut View, keys: &str| {
            for c in keys.chars() {
                view.press(char_key(c), &report);
            }
        };
        press(&mut view, "j");
        assert_eq!(
            (view.day, view.focus),
            (35, 0),
            "other weeks land on Monday"
        );
        press(&mut view, "k");
        assert_eq!(view.day, today, "this week lands on today");
        press(&mut view, "kkkkk");
        assert_eq!(view.day, 56, "weeks wrap from first to last");
        press(&mut view, "jjjjjl");
        assert_eq!(
            (view.day, view.focus),
            (today, 0),
            "h/l no longer switch panels"
        );

        view.press(key(KeyCode::Enter), &report);
        assert_eq!(
            (view.focus, view.day),
            (DAYS, today),
            "Enter opens the week's days"
        );
        press(&mut view, "jjjj");
        assert_eq!(view.day, 28, "rows wrap from Sunday to Monday");
        press(&mut view, "kh");
        assert_eq!(view.day, 33);
        press(&mut view, "ll");
        assert_eq!(view.day, 28);
        view.settings.cards = true;
        view.columns = 4;
        let mut seen = Vec::new();
        for c in "jjkl".chars() {
            press(&mut view, &c.to_string());
            seen.push(view.day);
        }
        assert_eq!(
            seen,
            [32, 28, 32, 33],
            "cards move by rows and wrap in a column"
        );

        view.press(key(KeyCode::Tab), &report);
        press(&mut view, "h");
        assert_eq!((view.focus, view.day), (2, 21), "bar charts step weeks");
        view.press(key(KeyCode::Tab), &report);
        view.press(key(KeyCode::Tab), &report);
        press(&mut view, "l");
        assert_eq!((view.focus, view.day), (4, 22), "line charts step days");
        press(&mut view, "L");
        assert_eq!(view.day, today);

        view.press(key(KeyCode::Enter), &report);
        let day = view.day;
        press(&mut view, "l");
        assert_eq!(view.day, day + 1);
        press(&mut view, "LLLLLLLLLL");
        assert_eq!((view.day / 7, view.zoom.as_ref().unwrap().start), (8, 4));
        view.press(key(KeyCode::Tab), &report);
        view.press(key(KeyCode::Tab), &report);
        assert_eq!(view.focus, 2, "zoom skips the days panel");
        assert!(view.press(char_key('q'), &report));
        assert!(view.zoom.is_none());
        assert!(!view.press(char_key('q'), &report));
    }

    #[test]
    fn control_scroll_moves_half_a_page_and_survives_redraw() {
        let report = report();
        let mut view = View::new(&report, Settings::default());
        let mut terminal = Terminal::new(TestBackend::new(140, 25)).unwrap();
        let streams = HashMap::new();
        let mut draw = |view: &mut View| {
            terminal
                .draw(|f| view.draw(f, &report, &streams, false))
                .unwrap();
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

    #[test]
    fn focusing_a_top_panel_returns_the_page_to_its_top() {
        // 140 columns is the wide layout: the overview and Distance share the first row.
        let report = report();
        let mut terminal = Terminal::new(TestBackend::new(140, 25)).unwrap();
        let streams = HashMap::new();
        let mut draw = |view: &mut View| {
            terminal
                .draw(|f| view.draw(f, &report, &streams, false))
                .unwrap();
        };
        let down = KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL);
        for (to, focus) in [(key(KeyCode::BackTab), 0), (key(KeyCode::Tab), 2)] {
            let mut view = View::new(&report, Settings::default());
            view.press(key(KeyCode::Tab), &report);
            for _ in 0..3 {
                view.press(down, &report);
            }
            draw(&mut view);
            assert!(view.dashboard_top > 1);
            view.press(to, &report);
            draw(&mut view);
            assert_eq!((view.focus, view.dashboard_top), (focus, 0));
        }
    }

    fn screen(terminal: &Terminal<TestBackend>) -> String {
        ui::text(terminal.backend().buffer(), false)
    }

    #[test]
    fn days_panel_opens_a_day_and_measures_marked_ranges_and_laps() {
        let report = crate::detail::tests::report();
        let mut view = View::new(&report, Settings::default());
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        let mut streams = HashMap::new();
        view.press(key(KeyCode::Tab), &report);
        assert_eq!(view.focus, DAYS);
        view.press(char_key('k'), &report);
        assert_eq!(view.day, 2);
        assert!(view.wanted(&report).is_empty());
        view.press(char_key('j'), &report);
        assert_eq!(view.wanted(&report), ["i217772515"]);

        terminal
            .draw(|f| view.draw(f, &report, &streams, false))
            .unwrap();
        assert!(screen(&terminal).contains("│ run"));
        view.press(
            KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL),
            &report,
        );
        terminal
            .draw(|f| view.draw(f, &report, &streams, false))
            .unwrap();
        assert!(view.settings.cards && screen(&terminal).contains("✓ 115%"));

        view.press(key(KeyCode::Enter), &report);
        terminal
            .draw(|f| view.draw(f, &report, &streams, false))
            .unwrap();
        assert!(screen(&terminal).contains("Loading streams"));
        streams.insert(
            "i217772515".to_string(),
            Load::Ready(crate::detail::tests::streams()),
        );
        terminal
            .draw(|f| view.draw(f, &report, &streams, false))
            .unwrap();
        let column = 2700 / 111;
        view.press(char_key('l'), &report);
        view.press(char_key(' '), &report);
        view.press(char_key('L'), &report);
        terminal
            .draw(|f| view.draw(f, &report, &streams, false))
            .unwrap();
        assert!(screen(&terminal).contains("Range · measuring"));
        view.press(char_key(' '), &report);
        let cursor = view.detail.as_ref().unwrap().cursor;
        assert_eq!(
            (cursor.mark, cursor.range),
            (None, Some((column, 11 * column)))
        );
        terminal
            .draw(|f| view.draw(f, &report, &streams, false))
            .unwrap();
        assert!(
            screen(&terminal).contains("0:24 → 4:24"),
            "{}",
            screen(&terminal)
        );

        view.press(char_key('j'), &report);
        view.press(char_key('j'), &report);
        let cursor = view.detail.as_ref().unwrap().cursor;
        assert_eq!(
            (cursor.lap, cursor.range, cursor.at),
            (Some(1), Some((660, 960)), 660)
        );
        view.press(key(KeyCode::Esc), &report);
        assert!(view.detail.as_ref().unwrap().cursor.span().is_none());
        view.press(key(KeyCode::Esc), &report);
        assert!(view.detail.is_none());
        view.press(key(KeyCode::Enter), &report);
        assert!(view.press(char_key('q'), &report) && view.detail.is_none());
        assert!(!view.press(char_key('q'), &report));
    }
}
