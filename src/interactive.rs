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
    days::Pick,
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
    /// Which of the day's `pairs` the cursor is on.
    pair: usize,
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
                    pair: self.pair,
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
            (self.day, self.pair) = (detail.day, detail.pair);
            self.detail = None;
            self.reveal = Some(Reveal::Panel);
        }
    }

    fn go(&mut self, day: usize) {
        (self.day, self.pair) = (day, 0);
    }

    /// hjkl move through what the focused panel lays out: weeks down the overview, workouts in
    /// the Days panel, weeks across the bar charts and days across the line charts. H/L change
    /// week wherever h/l move by day.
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
            (DAYS, 'H' | 'L') => {
                let days = report.days.len();
                self.go((self.day + if c == 'L' { 7 } else { days - 7 }) % days);
                self.reveal = Some(Reveal::Panel);
            }
            (DAYS, _) => {
                // j/k pass through every workout of a day before leaving it.
                let last = |day: usize| report.calendar[day].pairs().len().saturating_sub(1);
                match c {
                    'j' if self.pair < last(self.day) => self.pair += 1,
                    'k' if self.pair > 0 => self.pair -= 1,
                    _ => {
                        let cols = if self.settings.cards { self.columns } else { 1 };
                        self.go(week * 7 + crate::days::step(self.day % 7, c, cols));
                        if c == 'k' {
                            self.pair = last(self.day);
                        }
                    }
                }
                self.reveal = Some(Reveal::Panel);
            }
            (2 | 3, 'h' | 'l' | 'H' | 'L') => {
                let forward = c.eq_ignore_ascii_case(&'l');
                self.select_week(wrap(week, forward, weeks), report);
            }
            (_, 'h' | 'l') if !weekly_chart && self.focus > DAYS => {
                self.go(wrap(self.day, c == 'l', report.days.len()));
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
            self.go(step(self.day, report.days.len()));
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
        let today = report.today_index.filter(|today| today / 7 == week);
        self.go(today.unwrap_or(week * 7));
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
        match moved(self.day) {
            Some(day) => self.day = day,
            None => self.go(report.today_index.unwrap_or(0)),
        }
        let pairs = report.calendar[self.day].pairs().len();
        self.pair = self.pair.min(pairs.saturating_sub(1));
        self.detail = self.detail.take().and_then(|mut detail| {
            detail.day = moved(detail.day)?;
            let pairs = report.calendar[detail.day].pairs().len();
            detail.pair = detail.pair.min(pairs.saturating_sub(1));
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

    /// Where the user is, and the keys that work there.
    fn footer(&self, report: &Report) -> (String, String) {
        let (label, help) = if let Some(open) = &self.detail {
            let (run, plan) = detail::pair_of(report, open.day, open.pair);
            let name = run
                .map(|r| &r.session)
                .or(plan.map(|p| &p.session))
                .map_or("Rest", |s| s.name.as_str());
            (
                format!(" › {} · {name} ", report.date(open.day).format("%a %d %b")),
                "h/l move · H/L jump · Space mark · j/k laps · Tab session · Esc clear · q back",
            )
        } else if let Some(zoom) = &self.zoom {
            let end = report.weeks[zoom.start + zoom.len - 1].start + chrono::Days::new(6);
            (
                format!(
                    " {}  {} to {} ",
                    PANEL_NAMES[self.focus],
                    report.weeks[zoom.start].start.format("%m-%d"),
                    end.format("%m-%d")
                ),
                "h/l pan · H/L weeks · Tab/⇧Tab panels · Ctrl-D/U scroll · q/Esc back",
            )
        } else {
            let keys = match self.focus {
                0 => "j/k weeks · Enter days",
                DAYS => "hjkl workouts · H/L weeks · Enter open",
                2 | 3 => "h/l weeks · Enter zoom",
                _ => "h/l days · H/L weeks · Enter zoom",
            };
            (format!(" › {} ", PANEL_NAMES[self.focus]), keys)
        };
        let dashboard = if self.detail.is_none() && self.zoom.is_none() {
            " · Tab/⇧Tab panels · Ctrl-O rows/cards · Ctrl-D/U scroll · q quit"
        } else {
            ""
        };
        let refresh = match &self.refresh {
            Refresh::Idle => "R refresh".to_string(),
            Refresh::Requested | Refresh::Running => "R refreshing…".to_string(),
            Refresh::Failed(err) => format!("R refresh failed: {err}"),
        };
        let help = format!(
            " {help}{dashboard} · {refresh} · Ctrl-G graphs: {} · Ctrl-T theme: {}",
            self.settings.graph.name(),
            self.settings.theme.name()
        );
        (label, help)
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
        let width = area.width.min(240);
        let (label, help) = self.footer(report);
        let footer = wrapped(&format!("{label}{help}"), width).min(4);
        let height = area.height - footer;
        self.height = height;
        let (source, top): (Buffer, u16) = if let Some(open) = &mut self.detail {
            let (run, _) = detail::pair_of(report, open.day, open.pair);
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
            (source, open.top)
        } else if let Some(zoom) = &mut self.zoom {
            let window = report.window(zoom.start, zoom.len);
            let source = ui::zoom(
                &window,
                self.focus,
                (width, height),
                self.day - zoom.start * 7,
                &self.settings,
            );
            zoom.top = zoom.top.min(source.area.height.saturating_sub(height));
            (source, zoom.top)
        } else {
            let pick = Pick {
                day: self.day,
                pair: self.pair,
            };
            let (mut source, panels) = ui::dashboard(report, width, Some(pick), &self.settings);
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
            (source, self.dashboard_top)
        };
        self.reveal = None;
        for y in 0..height.min(source.area.height - top) {
            for x in 0..width {
                frame.buffer_mut()[(x, y)] = source[(x, y + top)].clone();
            }
        }
        let line = Line::from(vec![
            Span::styled(label, Style::new().fg(ACCENT).bold()),
            Span::raw(help),
        ]);
        frame.render_widget(
            Paragraph::new(line).wrap(ratatui::widgets::Wrap { trim: true }),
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

/// Lines `text` takes once wrapped at spaces, as `Wrap` does it.
fn wrapped(text: &str, width: u16) -> u16 {
    let (mut lines, mut used) = (1, 0);
    for word in text.split_whitespace() {
        let len = word.chars().count();
        if used > 0 && used + 1 + len > usize::from(width) {
            lines += 1;
            used = len;
        } else {
            used += len + usize::from(used > 0);
        }
    }
    lines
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
    fn days_cursor_visits_every_workout_and_changes_week() {
        let mut report = report();
        let plan = |name: &str| crate::data::Planned {
            session: crate::data::Session {
                name: name.into(),
                ..Default::default()
            },
            steps: Vec::new(),
            done: false,
        };
        report.calendar[29].plans = vec![plan("Easy 50m"), plan("Easy 50m")];
        let mut view = View::new(&report, Settings::default());
        (view.focus, view.day) = (DAYS, 28);
        for cards in [false, true] {
            (view.settings.cards, view.columns) = (cards, 1);
            let mut seen = Vec::new();
            for c in "jjjkkk".chars() {
                view.press(char_key(c), &report);
                seen.push((view.day, view.pair));
            }
            assert_eq!(
                seen,
                [(29, 0), (29, 1), (30, 0), (29, 1), (29, 0), (28, 0)],
                "cards: {cards}"
            );
        }
        for (keys, day) in [("lL", 36), ("H", 29), ("HHHHH", 57), ("L", 1)] {
            for c in keys.chars() {
                view.press(char_key(c), &report);
            }
            assert_eq!((view.day, view.pair), (day, 0), "{keys}");
        }
        view.day = 29;
        view.press(char_key('j'), &report);
        view.press(key(KeyCode::Enter), &report);
        assert_eq!(
            view.detail.as_ref().unwrap().pair,
            1,
            "opens the one picked"
        );
        view.press(key(KeyCode::Tab), &report);
        view.press(char_key('q'), &report);
        assert_eq!(
            (view.day, view.pair),
            (29, 0),
            "back on the one last viewed"
        );
    }

    #[test]
    fn footer_shows_all_its_keys_at_any_width() {
        let report = report();
        for width in [40, 80, 120, 160, 200] {
            for focus in 0..PANEL_NAMES.len() {
                let mut view = View::new(&report, Settings::default());
                view.focus = focus;
                let mut terminal = Terminal::new(TestBackend::new(width, 30)).unwrap();
                terminal
                    .draw(|f| view.draw(f, &report, &HashMap::new(), false))
                    .unwrap();
                let plain = screen(&terminal);
                assert!(
                    width < 80 || plain.contains("classic"),
                    "{width}, panel {focus}"
                );
            }
        }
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
        assert_eq!(view.dashboard_top, view.height / 2);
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
