use std::{
    collections::HashMap,
    io,
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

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

use crate::keys::labels::*;
use crate::{
    api::Api,
    data::{Report, Streams},
    days::Pick,
    detail::{self, Cursor, Load},
    draft::{Change, Draft},
    external, journal, keys,
    library::Folder,
    planner::{Job, Mode, Register, Repeat, Selection, Sent, Writing, letter},
    settings::Settings,
    sheet::Conflicts,
    ui::{self, ACCENT, DAYS, PANEL_NAMES},
};

/// What the next dashboard draw scrolls into view.
#[derive(Clone, Copy, PartialEq)]
pub enum Reveal {
    Panel,
    Week,
}

/// Refetching the whole report in the background.
#[derive(Default, PartialEq)]
pub enum Refresh {
    #[default]
    Idle,
    Requested,
    Running,
    Failed(String),
}

pub struct View {
    pub local: crate::local::Local,
    pub focus: usize,
    help: Option<crate::palette::Help>,
    quit_until: Option<Instant>,
    pub day: usize,
    /// Which of the day's `pairs` the cursor is on.
    pub pair: usize,
    panels: [Rect; PANEL_NAMES.len()],
    dashboard_top: u16,
    height: u16,
    pub reveal: Option<Reveal>,
    pub settings: Settings,
    zoom: Option<Zoom>,
    detail: Option<Detail>,
    /// Cards per row in the Days panel, from the last draw.
    pub columns: usize,
    pub refresh: Refresh,
    /// The plan as on Intervals.icu, and as the draft leaves it.
    pub base: Report,
    pub report: Report,
    pub draft: Draft,
    /// Shown in place of the keys until the next one is pressed.
    pub notice: Option<String>,
    pub selection: Option<Selection>,
    /// What `y` and `d` last took, for `p`.
    pub register: Option<Register>,
    /// What `.` repeats.
    pub last: Option<Repeat>,
    pub mode: Mode,
    /// The workout library, once it is here, and how fetching it goes.
    pub library: Option<Vec<Folder>>,
    pub collection: crate::library::Collection,
    pub fetch: Refresh,
    /// The library folder saved to last.
    pub folder: Option<String>,
    /// Waiting for the event loop to start it.
    pub job: Option<Job>,
    /// Waiting for the event loop to open the editor.
    pub writing: Option<Writing>,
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
    reps: bool,
    frame: detail::Frame,
}

impl View {
    fn new(report: Report, settings: Settings) -> Self {
        Self {
            local: Default::default(),
            focus: 0,
            help: None,
            quit_until: None,
            day: report.today_index.unwrap_or(0),
            pair: 0,
            panels: [Rect::default(); PANEL_NAMES.len()],
            dashboard_top: 0,
            height: 0,
            reveal: None,
            settings,
            zoom: None,
            detail: None,
            columns: 0,
            refresh: Refresh::Idle,
            base: report.clone(),
            report,
            draft: Draft::default(),
            notice: None,
            selection: None,
            register: None,
            last: None,
            mode: Mode::Normal,
            library: None,
            collection: Default::default(),
            fetch: Refresh::Requested,
            folder: None,
            job: None,
            writing: None,
        }
    }

    /// Handles a key; false ends the program.
    fn press(&mut self, key: KeyEvent) -> bool {
        self.press_at(key, Instant::now())
    }

    fn expire_quit(&mut self, now: Instant) -> bool {
        self.quit_until.take_if(|until| now > *until).is_some()
    }

    fn press_at(&mut self, key: KeyEvent, now: Instant) -> bool {
        self.expire_quit(now);
        let pending = self.quit_until.take().is_some();
        if pending && BACK.matches(key) {
            return true;
        }
        if self.on_dashboard()
            && self.help.is_none()
            && matches!(self.mode, Mode::Normal | Mode::Recover)
            && CLOSE.matches(key)
        {
            if key.kind != KeyEventKind::Press {
                return true;
            }
            if !pending {
                self.quit_until = Some(now + Duration::from_millis(500));
                return true;
            }
        }
        if key
            .modifiers
            .intersects(KeyModifiers::ALT | KeyModifiers::SUPER | KeyModifiers::META)
        {
            return true;
        }
        if let Some(help) = &mut self.help {
            if !help.press(key) {
                self.help = None;
            }
            return true;
        }
        if HELP.matches(key)
            && (matches!(
                self.mode,
                Mode::Normal
                    | Mode::Review(_)
                    | Mode::Carry(_)
                    | Mode::Week(_)
                    | Mode::Compare(_)
                    | Mode::Build(_)
                    | Mode::Propose(_)
            ) || matches!(&self.mode,Mode::Steps(s) if !s.typing())
                || matches!(&self.mode, Mode::Batch(b) if b.editor.as_ref().is_none_or(|e| !e.typing()))
                || matches!(&self.mode, Mode::Manage(m) if m.can_help()))
        {
            self.help = Some(Default::default());
            return true;
        }
        self.notice = None;
        if !matches!(self.mode, Mode::Normal) {
            return self.press_mode(key);
        }
        if self
            .detail
            .as_ref()
            .is_some_and(|d| d.cursor.correcting.is_some())
        {
            if !key.modifiers.contains(KeyModifiers::CONTROL) {
                self.press_match(letter(key.code));
            }
            return true;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            match key.code {
                _ if STOP.matches(key) => return self.quit(),
                _ if REDO.matches(key) && self.on_dashboard() => self.travel(false),
                _ if PAGE_DOWN.matches(key) || PAGE_UP.matches(key) => {
                    let top = match (&mut self.detail, &mut self.zoom) {
                        (Some(detail), _) => {
                            detail.reps = false;
                            &mut detail.top
                        }
                        (None, Some(zoom)) => &mut zoom.top,
                        (None, None) => &mut self.dashboard_top,
                    };
                    let step = (self.height / 2).max(1);
                    *top = if PAGE_DOWN.matches(key) {
                        top.saturating_add(step)
                    } else {
                        top.saturating_sub(step)
                    };
                }
                _ if GRAPH.matches(key) => self.settings.graph = self.settings.graph.next(),
                _ if THEME.matches(key) => self.settings.theme = self.settings.theme.next(),
                _ if LAYOUT.matches(key) && self.detail.is_none() && self.zoom.is_none() => {
                    self.settings.cards = !self.settings.cards;
                    self.reveal = Some(Reveal::Panel);
                }
                _ => {}
            }
            return true;
        }
        if matches!(key.code, keys::REFRESH_ALT | keys::REFRESH) {
            if self.refresh != Refresh::Running {
                self.refresh = Refresh::Requested;
            }
            return true;
        }
        if self.detail.is_some() {
            self.press_detail(key);
            return true;
        }
        let code = match key.code {
            KeyCode::Char(c @ (keys::H | keys::J | keys::K | keys::L))
                if key.modifiers.contains(KeyModifiers::SHIFT) =>
            {
                KeyCode::Char(c.to_ascii_uppercase())
            }
            code => letter(code),
        };
        if self.zoom.is_none() && self.press_plan(code) {
            return true;
        }
        self.selection = None;
        match code {
            keys::NEXT
            | keys::PREV
            | keys::PANEL_LEFT
            | keys::PANEL_DOWN
            | keys::PANEL_UP
            | keys::PANEL_RIGHT => {
                let direction = if code == keys::NEXT && key.modifiers.contains(KeyModifiers::SHIFT)
                {
                    keys::PREV
                } else {
                    code
                };
                self.switch_panel(direction);
            }
            KeyCode::Char(
                c @ (keys::H | keys::J | keys::K | keys::L | keys::WEEK_BACK | keys::WEEK_AHEAD),
            ) => self.navigate(c),
            keys::OPEN if self.focus == 0 && self.zoom.is_none() => {
                self.focus = DAYS;
                self.reveal = Some(Reveal::Panel);
            }
            keys::OPEN if self.focus == DAYS && self.zoom.is_none() => {
                self.detail = Some(Detail {
                    day: self.day,
                    pair: self.pair,
                    cursor: Cursor {
                        pins: self
                            .local
                            .pins(detail::pair_of(&self.report, self.day, self.pair)),
                        ..Default::default()
                    },
                    top: 0,
                    reps: false,
                    frame: detail::Frame::default(),
                });
            }
            keys::OPEN if self.focus > DAYS && self.zoom.is_none() => {
                let len = self.report.weeks.len().div_ceil(2);
                let start = (self.day / 7)
                    .saturating_sub(len / 2)
                    .min(self.report.weeks.len() - len);
                self.zoom = Some(Zoom { start, len, top: 0 });
            }
            keys::BACK | keys::CLOSE => {
                if self.zoom.take().is_none() {
                    return self.quit();
                }
                self.reveal = Some(Reveal::Panel);
            }
            _ => {}
        }
        true
    }

    fn press_match(&mut self, code: KeyCode) {
        let d = self.detail.as_mut().unwrap();
        let (Some(run), Some(plan)) = detail::pair_of(&self.report, d.day, d.pair) else {
            return;
        };
        let c = &mut d.cursor;
        let rep = c.correcting.unwrap();
        let n = d.frame.assignments.len();
        match code {
            keys::CANCEL | keys::CLOSE => {
                c.pins = self.local.pins((Some(run), Some(plan)));
                c.correcting = None;
            }
            keys::KEEP => {
                self.local.correct(run, plan, c.pins.clone());
                c.correcting = None;
                self.notice = Some("Lap matches saved locally".into());
            }
            keys::REP_NEXT | keys::REP_PREV if n > 0 => {
                c.correcting = Some((rep + if code == keys::REP_NEXT { 1 } else { n - 1 }) % n);
            }
            keys::PIN => {
                if let Some(lap) = d.frame.assignments[rep] {
                    c.pins.insert(rep, lap);
                }
            }
            keys::AUTO => {
                c.pins.remove(&rep);
            }
            keys::SKIP => {
                c.pins.insert(rep, 0);
            }
            keys::LAP_PREV | keys::LAP_NEXT => {
                let mut options = vec![];
                for (i, l) in run.laps.iter().enumerate() {
                    if l.start < l.end
                        && l.end < d.frame.samples
                        && c.pins.iter().all(|(&r, &p)| {
                            p == 0
                                || r == rep
                                || if r < rep {
                                    run.laps[p - 1].end <= l.start && p <= i
                                } else {
                                    l.end <= run.laps[p - 1].start && p > i + 1
                                }
                        })
                    {
                        options.push(i + 1);
                    }
                }
                let current = d.frame.assignments[rep];
                if options.is_empty() {
                    self.notice = Some("No free lap between fixed matches".into());
                    return;
                }
                let next = if code == keys::LAP_NEXT {
                    options
                        .iter()
                        .find(|&&i| Some(i) > current)
                        .unwrap_or(&options[0])
                } else {
                    options
                        .iter()
                        .rev()
                        .find(|&&i| Some(i) < current)
                        .unwrap_or(options.last().unwrap())
                };
                c.pins.insert(rep, *next);
            }
            _ => {}
        }
    }

    fn press_detail(&mut self, key: KeyEvent) {
        let Some(detail) = &mut self.detail else {
            return;
        };
        let (run, _) = detail::pair_of(&self.report, detail.day, detail.pair);
        let laps = run.map_or(&[][..], |r| &r.laps);
        let end = detail.frame.samples.saturating_sub(1);
        let cursor = &mut detail.cursor;
        let (first, last) = cursor
            .zoom()
            .filter(|&(a, b)| a < b && b <= end)
            .unwrap_or((0, end));
        let column = ((last - first + 1) / usize::from(detail.frame.graph.max(1))).max(1);
        let mut close = false;
        if matches!(
            key.code,
            keys::LEFT
                | keys::RIGHT
                | keys::EARLIER
                | keys::LATER
                | keys::START
                | keys::END
                | keys::START_ALT
                | keys::END_ALT
                | keys::HOME_KEY
                | keys::END_KEY
                | KeyCode::Left
                | KeyCode::Right
                | keys::MARK
                | keys::TARGETS
        ) {
            detail.reps = false;
            detail.top = 0;
        }
        match key.code {
            keys::CLOSE => close = true,
            keys::MATCH if !detail.frame.assignments.is_empty() && !laps.is_empty() => {
                cursor.correcting = Some(
                    cursor
                        .lap
                        .and_then(|lap| {
                            detail
                                .frame
                                .assignments
                                .iter()
                                .position(|&n| n == Some(lap + 1))
                        })
                        .unwrap_or(0),
                );
                detail.reps = true;
            }
            keys::MATCH => self.notice = Some("Requires planned reps and recorded laps".into()),
            keys::TARGETS => cursor.hide_targets = !cursor.hide_targets,
            keys::REPS => {
                if let Some(y) = detail.frame.comparison.or(detail.frame.laps) {
                    detail.reps = !detail.reps;
                    detail.top = if detail.reps { y } else { 0 }
                }
            }
            keys::ZOOM => {
                if cursor.zoom_in((first, last)) {
                    detail.reps = false;
                    detail.top = 0;
                } else {
                    self.notice = Some(format!("Mark a smaller range with {MARK} twice"));
                }
            }
            keys::BACK if cursor.zoom().is_some() => {
                cursor.zoom_out();
                detail.reps = false;
                detail.top = 0;
            }
            keys::BACK if cursor.span().is_none() => close = true,
            keys::BACK => {
                *cursor = Cursor {
                    at: cursor.at,
                    pins: std::mem::take(&mut cursor.pins),
                    hide_targets: cursor.hide_targets,
                    ..Cursor::default()
                }
            }
            keys::LEFT | KeyCode::Left => cursor.at = cursor.at.saturating_sub(column).max(first),
            keys::RIGHT | KeyCode::Right => cursor.at = (cursor.at + column).min(last),
            keys::EARLIER => cursor.at = cursor.at.saturating_sub(10 * column).max(first),
            keys::LATER => cursor.at = (cursor.at + 10 * column).min(last),
            keys::START | keys::START_ALT | keys::HOME_KEY => cursor.at = first,
            keys::END | keys::END_ALT | keys::END_KEY => cursor.at = last,
            keys::MARK => {
                cursor.lap = None;
                match cursor.mark.take() {
                    Some(mark) => cursor.range = Some((mark.min(cursor.at), mark.max(cursor.at))),
                    None => {
                        cursor.mark = Some(cursor.at);
                        cursor.range = None;
                    }
                }
            }
            keys::ROW_DOWN | keys::ROW_UP | keys::PICK_DOWN | keys::PICK_UP if !laps.is_empty() => {
                let forward = matches!(key.code, keys::ROW_DOWN | keys::PICK_DOWN);
                let n = match cursor.lap {
                    None if forward => 0,
                    None => laps.len() - 1,
                    Some(n) if forward => (n + 1) % laps.len(),
                    Some(n) => (n + laps.len() - 1) % laps.len(),
                };
                if detail.top > 0 {
                    detail.reps = true;
                }
                *cursor = Cursor {
                    at: laps[n].start,
                    pins: std::mem::take(&mut cursor.pins),
                    hide_targets: cursor.hide_targets,
                    correcting: None,
                    levels: vec![],
                    mark: None,
                    range: Some((laps[n].start, laps[n].end)),
                    lap: Some(n),
                };
            }
            keys::NEXT | keys::PREV => {
                let count = self.report.calendar[detail.day].pairs().len().max(1);
                let forward =
                    key.code == keys::NEXT && !key.modifiers.contains(KeyModifiers::SHIFT);
                detail.pair = (detail.pair + if forward { 1 } else { count - 1 }) % count;
                detail.cursor = Cursor {
                    pins: self
                        .local
                        .pins(detail::pair_of(&self.report, detail.day, detail.pair)),
                    ..Default::default()
                };
                detail.reps = false;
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

    fn on_dashboard(&self) -> bool {
        self.detail.is_none() && self.zoom.is_none()
    }

    fn last_pair(&self, day: usize) -> usize {
        self.report.calendar[day].pairs().len().saturating_sub(1)
    }

    /// Keeps the cursor on a workout the day still has.
    pub fn clamp(&mut self) {
        self.pair = self.pair.min(self.last_pair(self.day));
        let last = self.detail.as_ref().map(|d| self.last_pair(d.day));
        if let (Some(detail), Some(last)) = (&mut self.detail, last) {
            detail.pair = detail.pair.min(last);
        }
    }

    pub fn go(&mut self, day: usize) {
        (self.day, self.pair) = (day, 0);
    }

    fn switch_panel(&mut self, direction: KeyCode) {
        let charts = DAYS + 1;
        let end = self.panels.len();
        let split = self.panels[0].x != self.panels[charts].x;
        let forward = matches!(direction, keys::NEXT | keys::PANEL_DOWN | keys::PANEL_RIGHT);
        let cycle = |first: usize, last: usize| {
            let count = last - first;
            first + (self.focus - first + if forward { 1 } else { count - 1 }) % count
        };
        self.focus = if let Some(zoom) = &mut self.zoom {
            zoom.top = 0;
            cycle(charts, end)
        } else if !split || matches!(direction, keys::NEXT | keys::PREV) {
            cycle(0, end)
        } else if matches!(direction, keys::PANEL_LEFT | keys::PANEL_RIGHT) {
            // Align with the closest panel top even when Days changes height.
            let opposite = if self.focus < charts {
                charts..end
            } else {
                0..charts
            };
            let y = self.panels[self.focus].y;
            opposite
                .min_by_key(|&i| self.panels[i].y.abs_diff(y))
                .unwrap()
        } else if self.focus < charts {
            cycle(0, charts)
        } else {
            cycle(charts, end)
        };
        self.reveal = Some(Reveal::Panel);
    }

    fn navigate(&mut self, c: char) {
        let weekly_chart = matches!(self.focus, 2 | 3);
        if self.zoom.is_some() {
            match c {
                keys::H | keys::L => self.step(c == keys::L, weekly_chart),
                keys::WEEK_BACK | keys::WEEK_AHEAD => self.step(c == keys::WEEK_AHEAD, true),
                _ => {}
            }
            return;
        }
        let weeks = self.report.weeks.len();
        let week = self.day / 7;
        let wrap =
            |i: usize, forward: bool, len: usize| (i + if forward { 1 } else { len - 1 }) % len;
        match (self.focus, c) {
            (0, keys::J | keys::K | keys::WEEK_BACK | keys::WEEK_AHEAD) => {
                self.select_week(wrap(week, matches!(c, keys::J | keys::WEEK_AHEAD), weeks));
                self.reveal = Some(Reveal::Week);
            }
            (DAYS, keys::WEEK_BACK | keys::WEEK_AHEAD) => {
                let days = self.report.days.len();
                self.go((self.day + if c == keys::WEEK_AHEAD { 7 } else { days - 7 }) % days);
                self.reveal = Some(Reveal::Panel);
            }
            (DAYS, _) => {
                // j/k pass through every workout of a day before leaving it.
                match c {
                    keys::J if self.pair < self.last_pair(self.day) => self.pair += 1,
                    keys::K if self.pair > 0 => self.pair -= 1,
                    _ => {
                        let cols = if self.settings.cards { self.columns } else { 1 };
                        self.go(week * 7 + crate::days::step(self.day % 7, c, cols));
                        if c == keys::K {
                            self.pair = self.last_pair(self.day);
                        }
                    }
                }
                self.reveal = Some(Reveal::Panel);
            }
            (2 | 3, keys::H | keys::L | keys::WEEK_BACK | keys::WEEK_AHEAD) => {
                let forward = matches!(c, keys::L | keys::WEEK_AHEAD);
                self.select_week(wrap(week, forward, weeks));
            }
            (_, keys::H | keys::L) if !weekly_chart && self.focus > DAYS => {
                self.go(wrap(self.day, c == keys::L, self.report.days.len()));
            }
            (_, keys::WEEK_BACK | keys::WEEK_AHEAD) if self.focus > DAYS => {
                self.select_week(wrap(week, c == keys::WEEK_AHEAD, weeks));
            }
            _ => {}
        }
    }

    fn step(&mut self, forward: bool, weekly: bool) {
        let step = |i: usize, len: usize| {
            if forward {
                (i + 1).min(len - 1)
            } else {
                i.saturating_sub(1)
            }
        };
        if weekly {
            let week = step(self.day / 7, self.report.weeks.len());
            if week != self.day / 7 {
                self.select_week(week);
            }
        } else {
            self.go(step(self.day, self.report.days.len()));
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
    pub(crate) fn select_week(&mut self, week: usize) {
        let today = self.report.today_index.filter(|today| today / 7 == week);
        self.go(today.unwrap_or(week * 7));
    }

    /// Takes in a refreshed report. The draft stays on top of it, and the view on the same
    /// dates when the report starts later, as it does once a new week begins.
    fn replace(&mut self, fresh: Report) {
        let picked = |day: usize, pair: usize| {
            let d = &self.report.calendar[day];
            let (r, p) = *d.pairs().get(pair)?;
            Some((
                r.map(|i| d.runs[i].session.id.clone()),
                p.map(|i| d.plans[i].key),
            ))
        };
        let selected = picked(self.day, self.pair);
        let opened = self.detail.as_ref().and_then(|d| picked(d.day, d.pair));
        let shift = (fresh.weeks[0].start - self.base.weeks[0].start).num_days();
        if shift != 0 {
            self.selection = None;
        }
        self.draft.settle(&fresh.events);
        self.report = fresh.drafted(&self.draft.changes);
        self.base = fresh;
        let days = self.report.days.len();
        let moved = |day: usize| {
            usize::try_from(day as i64 - shift)
                .ok()
                .filter(|&d| d < days)
        };
        match moved(self.day) {
            Some(day) => self.day = day,
            None => self.go(self.report.today_index.unwrap_or(0)),
        }
        self.detail = self.detail.take().and_then(|mut detail| {
            detail.day = moved(detail.day)?;
            Some(detail)
        });
        if let Some(zoom) = &mut self.zoom {
            let start = zoom.start as i64 - shift / 7;
            zoom.start = start.clamp(0, (self.report.weeks.len() - zoom.len) as i64) as usize;
        }
        let find = |day: usize, sel: Option<(Option<String>, Option<crate::workout::PlanKey>)>| {
            let (run, key) = sel?;
            let d = &self.report.calendar[day];
            d.pairs().iter().position(|&(r, p)| {
                if let Some(id) = &run {
                    r.is_some_and(|i| d.runs[i].session.id == *id)
                } else {
                    p.is_some_and(|i| Some(d.plans[i].key) == key)
                }
            })
        };
        if let Some(i) = find(self.day, selected) {
            self.pair = i;
        }
        if let Some(d) = &mut self.detail
            && opened.is_some()
        {
            if let Some(i) = find(d.day, opened) {
                d.pair = i;
                let (run, plan) = detail::pair_of(&self.report, d.day, i);
                let changed = |lap: usize, range: Option<(usize, usize)>| {
                    run.and_then(|r| r.laps.get(lap)).map(|l| (l.start, l.end)) != range
                };
                if d.cursor.lap.is_some_and(|lap| changed(lap, d.cursor.range))
                    || d.cursor
                        .levels
                        .iter()
                        .any(|l| l.lap.is_some_and(|lap| changed(lap, Some(l.range))))
                {
                    d.cursor = Cursor {
                        hide_targets: d.cursor.hide_targets,
                        ..Cursor::default()
                    };
                }
                d.cursor.correcting = None;
                d.cursor.pins = self.local.pins((run, plan));
            } else {
                // Never transfer marks or zoom to a different activity.
                self.detail = None;
                self.reveal = Some(Reveal::Panel);
            }
        }
        self.clamp();
    }

    /// Activities whose streams should be on hand: the open day, or the day picked in the Days panel.
    fn wanted(&self) -> Vec<String> {
        let day = match &self.detail {
            Some(detail) => detail.day,
            None if self.focus == DAYS && self.zoom.is_none() => self.day,
            None => return Vec::new(),
        };
        self.report.calendar[day]
            .runs
            .iter()
            .map(|r| r.session.id.clone())
            .collect()
    }

    /// The lines under the page: the draft and what it asks, or where the user is and the keys
    /// that work there.
    fn footer(&self, width: u16) -> Vec<Line<'static>> {
        let (mut lines, idle) = self.plan_footer();
        if self.quit_until.is_some() {
            if !idle {
                lines.pop();
            }
            lines.push(Line::from(vec![
                ui::badge("QUIT", ACCENT),
                Span::raw(format!(" Press {CLOSE} again to quit · {BACK} cancel")),
            ]));
        } else if idle {
            let (mode, role, panel, help) = self.keys();
            let mut line = Line::from(vec![
                ui::badge(mode, role),
                Span::styled(panel, Style::new().fg(role).bold()),
                Span::raw(help),
            ]);
            if self.on_dashboard() && self.focus <= DAYS {
                let extra = Span::styled(
                    format!(
                        "  {} compare  {} block",
                        crate::palette::Action::Compare.key(),
                        crate::palette::Action::Build.key()
                    ),
                    Style::new().fg(ACCENT).bold(),
                );
                if line.width() + extra.width() <= usize::from(width) {
                    line.spans.push(extra);
                }
            }
            if self.on_dashboard() {
                let hint = format!("  {PANEL_LEFT}{PANEL_DOWN}{PANEL_UP}{PANEL_RIGHT} panels");
                if line.width() + hint.len() <= usize::from(width) {
                    line.spans
                        .push(Span::styled(hint, Style::new().fg(ACCENT).bold()));
                }
            }
            lines.push(line);
        }
        lines
    }

    fn keys(&self) -> (&'static str, Color, String, String) {
        let theme = self.settings.theme.name();
        let date = self.report.date(self.day).format("%a %d %b");

        if self
            .detail
            .as_ref()
            .is_some_and(|d| d.cursor.correcting.is_some())
        {
            return (
                "MATCH",
                ACCENT,
                String::new(),
                format!(
                    " {} · {HELP}",
                    keys::hints(keys::Scope::Match).replace(" · ", "  ")
                ),
            );
        }
        let (mode, role, hints) = if self.detail.is_some() {
            ("RUN", ui::ACTUAL, keys::hints(keys::Scope::Run))
        } else if self.zoom.is_some() {
            (
                "ZOOM",
                ui::PLAN,
                format!("{LEFT}/{RIGHT} pan · {PREVIOUS_WEEK}/{NEXT_WEEK} weeks · {CLOSE} back"),
            )
        } else {
            (
                "NORMAL",
                ACCENT,
                match self.focus {
                    0 => format!(
                        "{OPEN} days {} edit {} new {} library {COMMAND}",
                        crate::palette::Action::Text.key(),
                        crate::palette::Action::New.key(),
                        crate::palette::Action::Manage.key()
                    ),
                    DAYS => format!(
                        "{} edit {} steps {NAME} name {} new {} library {COMMAND}",
                        crate::palette::Action::Text.key(),
                        crate::palette::Action::Steps.key(),
                        crate::palette::Action::New.key(),
                        crate::palette::Action::Manage.key()
                    ),
                    _ => format!("{LEFT}/{RIGHT} move · {OPEN} zoom"),
                },
            )
        };
        let state = match &self.refresh {
            Refresh::Running | Refresh::Requested => "refreshing…".to_string(),
            Refresh::Failed(e) => format!("{REFRESH} retry · {e}"),
            Refresh::Idle => {
                if self.focus > DAYS || self.detail.is_some() {
                    format!("{} · {theme}", self.settings.graph.name())
                } else {
                    theme.into()
                }
            }
        };
        let panel = if self.detail.is_some() {
            String::new()
        } else {
            format!(
                "{} · ",
                if self.focus == 0 {
                    "Weeks"
                } else {
                    PANEL_NAMES[self.focus]
                }
            )
        };
        (
            mode,
            role,
            format!(" {panel}{date} "),
            if self.on_dashboard() && self.focus <= DAYS {
                format!(" {hints} {HELP} · {state}")
            } else {
                format!(" {hints} · {HELP} · {state}")
            },
        )
    }

    fn draw(&mut self, frame: &mut Frame<'_>, streams: &HashMap<String, Load>, color: bool) {
        let area = frame.area();
        if area.width < 30 || area.height < 5 {
            frame.render_widget(
                Paragraph::new(format!("Widen terminal · {CLOSE}{CLOSE} quit")),
                area,
            );
            return;
        }
        let width = area.width.min(240);
        let lines = self.footer(width);
        let rows = lines.iter().map(|line| wrapped(&line.to_string(), width));
        let footer = rows.sum::<u16>().min(area.height / 3);
        let height = area.height - footer;
        self.height = height;
        let (source, top): (Buffer, u16) = if let Some(open) = &mut self.detail {
            let (run, _) = detail::pair_of(&self.report, open.day, open.pair);
            let load = run.and_then(|r| streams.get(&r.session.id));
            let (source, info) = detail::render(
                &self.report,
                open.day,
                open.pair,
                &open.cursor,
                load,
                self.settings.graph,
                (width, height),
            );
            if open.reps {
                open.top = info.comparison.or(info.laps).unwrap_or(0);
                if let Some(rep) = open.cursor.correcting {
                    open.top = open
                        .top
                        .max((open.top + 4 + rep as u16).saturating_sub(height));
                } else if let (Some(first), Some(n)) = (info.laps, open.cursor.lap) {
                    let row = first + 2 + n as u16;
                    open.top = open.top.max((row + 2).saturating_sub(height));
                }
            }

            if info.samples > 0 {
                if open
                    .cursor
                    .levels
                    .first()
                    .is_some_and(|l| l.range.1 >= info.samples)
                    || open.cursor.span().is_some_and(|(_, b)| b >= info.samples)
                {
                    open.cursor.levels.clear();
                    open.cursor.range = None;
                    open.cursor.lap = None;
                    open.cursor.mark = None;
                }
                open.cursor.at = open.cursor.at.min(info.samples - 1);
            }
            open.frame = info;
            open.top = open.top.min(source.area.height.saturating_sub(height));
            (source, open.top)
        } else if let Some(zoom) = &mut self.zoom {
            let window = self.report.window(zoom.start, zoom.len);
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
                span: self.selection.as_ref().map(|_| self.span()),
                marks: self
                    .marked()
                    .map(|set| std::array::from_fn(|i| set.contains(&(self.day / 7 * 7 + i)))),
            };
            let (mut source, panels) =
                ui::dashboard(&self.report, width, Some(pick), &self.settings);
            self.panels = panels;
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
                Some(Reveal::Panel) if self.focus == DAYS && panel.height > height => {
                    let (y, h) = crate::days::selected_rows(
                        &self.report,
                        panel.width,
                        self.settings.cards,
                        pick,
                    );
                    let start = panel.y + y;
                    let end = start + h;
                    *top = (*top).clamp(panel.y, panel.bottom() - height);
                    if start < *top || end > *top + height {
                        *top = (end + 1).saturating_sub(height).min(start).max(panel.y);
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
        frame.render_widget(
            Paragraph::new(lines).wrap(ratatui::widgets::Wrap { trim: true }),
            Rect::new(0, height, width, footer),
        );
        let page = Rect::new(0, 0, width, height);
        self.draw_mode(frame.buffer_mut(), page);
        if let Some(help) = &self.help {
            help.draw(frame.buffer_mut(), page);
        }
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
    let (mut lines, mut used, mut space) = (1, 0, 0);
    for word in text.split(' ') {
        let len = word.chars().count();
        if len > 0 {
            if used > 0 && used + space + len > usize::from(width) {
                lines += 1;
                used = len;
            } else {
                used += len + if used > 0 { space } else { 0 };
            }
            space = 0;
        }
        space += 1;
    }
    lines
}

/// What background threads report back.
enum Message {
    Refreshed(Result<Report, String>),
    Streams(String, Result<Streams, String>),
    Checked(uuid::Uuid, Result<Conflicts, String>),
    Progress(usize),
    Sent(Sent),
    Library(Result<Vec<Folder>, String>),
    Saved(Result<(), String>, Vec<crate::library::history::Record>),
    Managed(Result<String, String>, Vec<crate::library::history::Record>),
}

/// Starts the work the view asked for.
fn start(view: &mut View, api: &Arc<Api>, sender: &mpsc::Sender<Message>) {
    if view.refresh == Refresh::Requested && matches!(view.mode, Mode::Normal) {
        view.refresh = Refresh::Running;
        let weeks = view.report.weeks.len() / 2;
        let (api, sender) = (api.clone(), sender.clone());
        thread::spawn(move || {
            let result = Report::load(&api, Local::now().date_naive(), weeks);
            let _ = sender.send(Message::Refreshed(result.map_err(|err| format!("{err:#}"))));
        });
    }
    if view.fetch == Refresh::Requested {
        view.fetch = Refresh::Running;
        let zones = view.base.zones.clone();
        let (api, sender) = (api.clone(), sender.clone());
        thread::spawn(move || {
            let result = api.library(&zones).map_err(|err| format!("{err:#}"));
            let _ = sender.send(Message::Library(result));
        });
    }
    let Some(job) = view.job.take() else { return };
    let replacement = match &job {
        Job::Save(saving) => crate::library::history::replacement(
            view.library.as_deref().unwrap_or_default(),
            saving,
        ),
        _ => None,
    };
    let athlete = view.base.athlete.clone();
    let zones = view.base.zones.clone();
    let (api, sender) = (api.clone(), sender.clone());
    thread::spawn(move || {
        let mut confirmed = vec![];
        let message = match job {
            Job::Check(id, changes) => {
                let result = api.conflicts(&changes, &zones);
                Message::Checked(id, result.map_err(|err| format!("{err:#}")))
            }
            Job::PasteTemplates(paste) => Message::Managed(
                api.paste_templates(&paste, &zones)
                    .map_err(|e| format!("{e:#}")),
                confirmed,
            ),
            Job::Manage(change) => Message::Managed(
                api.manage_tracked(&change, &zones, &mut confirmed)
                    .map_err(|e| format!("{e:#}")),
                confirmed,
            ),
            Job::Save(saving) => {
                let result = match replacement {
                    Some(change) => api
                        .manage_tracked(&change, &zones, &mut confirmed)
                        .map(|_| ()),
                    None if matches!(saving.place, crate::library::Place::Over(_)) => {
                        Err(anyhow::anyhow!("Template missing · reload library"))
                    }
                    None => api.save(&saving),
                };
                Message::Saved(result.map_err(|err| format!("{err:#}")), confirmed)
            }
            Job::Send(changes) => {
                let outcome = api.send_checked(&changes, &zones, |done| {
                    let _ = sender.send(Message::Progress(done));
                });
                let sent = outcome.sent.iter().map(|(_, c)| c.clone()).collect();
                let journal = write_journal(&athlete, sent)
                    .err()
                    .map(|err| err.to_string());
                Message::Sent(Sent { outcome, journal })
            }
        };
        let _ = sender.send(message);
    });
}

fn write_journal(athlete: &str, changes: Vec<Change>) -> io::Result<()> {
    if changes.is_empty() {
        return Ok(());
    }
    let path = journal::path().ok_or_else(|| io::Error::other("no HOME"))?;
    let at = Local::now();
    journal::append(
        &journal::for_athlete(&path, athlete)?,
        journal::Entry { at, changes },
    )
}

pub fn run(report: Report, api: Api, color: bool) -> io::Result<()> {
    let result = (|| {
        let mut terminal = ratatui::try_init()?;
        let api = Arc::new(api);
        let mut view = View::new(report, Settings::load());
        match crate::library::Collection::load(&view.base.athlete, &view.base.zones) {
            Ok(c) => view.collection = c,
            Err(e) => view.notice = Some(format!("Local templates unavailable · {e}")),
        }
        let mut checkpoint = match journal::path()
            .ok_or_else(|| io::Error::other("no state folder"))
            .and_then(|p| {
                crate::recovery::Checkpoint::open(p.parent().unwrap().into(), &view.base.athlete)
            }) {
            Ok((file, changes)) => {
                view.draft = changes;
                view.draft.settle(&view.base.events);
                if view.draft.recoverable() {
                    view.mode = Mode::Recover;
                }
                Some(file)
            }
            Err(e) => {
                view.notice = Some(format!("Draft recovery unavailable · {e}"));
                None
            }
        };
        let mut local_path = None;
        if checkpoint.is_some()
            && let Some(path) = journal::path()
        {
            let path = path.with_file_name(format!("local-{}.json", view.base.athlete));
            match crate::local::Local::load(&path) {
                Ok(local) => {
                    view.local = local;
                    local_path = Some(path);
                }
                Err(e) => view.notice = Some(format!("Local preferences unavailable · {e}")),
            }
        }
        let mut streams: HashMap<String, Load> = HashMap::new();
        let (sender, receiver) = mpsc::channel();
        let mut dirty = true;
        loop {
            if let Some(writing) = view.writing.take() {
                let result = external::run(&mut terminal, &writing.text, writing.line)?;
                view.written(writing, result);
                dirty = true;
            }
            start(&mut view, &api, &sender);
            for id in view.wanted() {
                if !streams.contains_key(&id) {
                    streams.insert(id.clone(), Load::Pending);
                    let (api, sender) = (api.clone(), sender.clone());
                    thread::spawn(move || {
                        let result = Streams::load(&api, &id).map_err(|err| format!("{err:#}"));
                        let _ = sender.send(Message::Streams(id, result));
                    });
                }
            }
            while let Ok(message) = receiver.try_recv() {
                dirty = true;
                match message {
                    Message::Refreshed(Ok(fresh)) if fresh.athlete != view.base.athlete => {
                        view.refresh = Refresh::Failed("Athlete changed · reopen intervals".into());
                    }
                    Message::Refreshed(Ok(fresh)) => {
                        if !matches!(view.mode, Mode::Normal) || view.refresh != Refresh::Running {
                            view.refresh = Refresh::Requested;
                            continue;
                        }
                        view.refresh = Refresh::Idle;
                        view.replace(fresh);
                        view.fetch = Refresh::Requested;
                        streams.clear();
                    }
                    Message::Refreshed(Err(err)) => view.refresh = Refresh::Failed(err),
                    Message::Streams(id, result) => {
                        streams.insert(id, result.map_or_else(Load::Failed, Load::Ready));
                    }
                    Message::Checked(id, result) => view.checked_for(id, result),
                    Message::Progress(done) => view.progress(done),
                    Message::Library(result) => view.shelve(result),
                    Message::Managed(result, confirmed) => {
                        let ok = result.is_ok();
                        view.managed(result);
                        if ok {
                            view.offer_calendar_updates(&confirmed);
                        }
                        view.remember_library(confirmed);
                    }
                    Message::Saved(result, confirmed) => {
                        let ok = result.is_ok();
                        view.saved(result);
                        if ok {
                            view.offer_calendar_updates(&confirmed);
                        }
                        view.remember_library(confirmed);
                    }
                    Message::Sent(sent) => {
                        if !view.sent(sent) {
                            if let Some(file) = &mut checkpoint {
                                file.store(&view.draft)?;
                            }
                            return Ok(());
                        }
                    }
                }
            }
            dirty |= view.expire_quit(Instant::now());
            if dirty {
                if let Some(file) = &mut checkpoint
                    && !matches!(view.mode, Mode::Recover)
                    && let Err(e) = file.store(&view.draft)
                {
                    view.notice = Some(format!("Draft checkpoint failed · {e}"));
                }
                if view.local.dirty {
                    let result = local_path
                        .as_deref()
                        .ok_or_else(|| io::Error::other("local storage unavailable"))
                        .and_then(|path| view.local.save(path));
                    if let Err(e) = result {
                        view.local.dirty = false;
                        view.notice = Some(format!("Changes only in this session · {e}"));
                    }
                }
                terminal.draw(|frame| view.draw(frame, &streams, color))?;
                dirty = false;
            }
            let poll = Duration::from_millis(100);
            let wait = view.quit_until.map_or(poll, |until| {
                poll.min(until.saturating_duration_since(Instant::now()))
            });
            if !event::poll(wait)? {
                continue;
            }
            match event::read()? {
                Event::Key(key) if key.kind != KeyEventKind::Release => {
                    let opening = view.detail.is_none();
                    let before = view.settings;
                    if !view.press(key) {
                        if matches!(view.mode, Mode::Quit) && key.code == keys::SAVE {
                            if let Err(e) = checkpoint
                                .as_mut()
                                .ok_or_else(|| io::Error::other("recovery unavailable"))
                                .and_then(|f| f.store(&view.draft))
                            {
                                view.mode = Mode::Normal;
                                view.notice = Some(format!("Could not save draft · {e}"));
                                dirty = true;
                                continue;
                            }
                        } else if !matches!(view.mode, Mode::Recover)
                            && let Some(file) = &mut checkpoint
                        {
                            file.store(&Default::default())?;
                        }
                        break;
                    }
                    if view.collection.dirty
                        && let Err(e) = view.collection.store(&view.base.athlete)
                    {
                        view.notice = Some(format!("Could not save local templates · {e}"));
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
                Event::Resize(..) => {
                    view.reveal = Some(Reveal::Panel);
                    dirty = true;
                }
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
        let mut view = View::new(report.clone(), Settings::default());
        view.focus = DAYS;
        let later = |days: u64| {
            let today = NaiveDate::from_ymd_opt(2026, 12, 3).unwrap();
            Report::empty(today + chrono::Days::new(days), 4)
        };
        view.press(key(KeyCode::Enter));
        assert!(view.press(char_key('R')));
        assert!(view.refresh == Refresh::Requested);
        view.refresh = Refresh::Running;
        view.press(char_key('r'));
        assert!(
            view.refresh == Refresh::Running,
            "no second fetch while one runs"
        );
        assert!(view.detail.is_some(), "R works inside an open day");
        let day = view.day;
        view.replace(later(7));
        assert_eq!(
            view.day,
            day - 7,
            "a week later the same date sits a week earlier"
        );
        assert_eq!(view.detail.as_ref().map(|d| d.day), Some(day - 7));
        view.replace(later(7 * 20));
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
            ..Default::default()
        };
        report.calendar[29].plans = vec![plan("Easy 50m"), plan("Easy 50m")];
        let mut view = View::new(report.clone(), Settings::default());
        (view.focus, view.day) = (DAYS, 28);
        for cards in [false, true] {
            (view.settings.cards, view.columns) = (cards, 1);
            let mut seen = Vec::new();
            for c in "jjjkkk".chars() {
                view.press(char_key(c));
                seen.push((view.day, view.pair));
            }
            assert_eq!(
                seen,
                [(29, 0), (29, 1), (30, 0), (29, 1), (29, 0), (28, 0)],
                "cards: {cards}"
            );
        }
        for (keys, day) in [("l]", 36), ("[", 29), ("[[[[[", 57), ("]", 1)] {
            for c in keys.chars() {
                view.press(char_key(c));
            }
            assert_eq!((view.day, view.pair), (day, 0), "{keys}");
        }
        view.day = 29;
        view.press(char_key('j'));
        view.press(key(KeyCode::Enter));
        assert_eq!(
            view.detail.as_ref().unwrap().pair,
            1,
            "opens the one picked"
        );
        view.press(key(KeyCode::Tab));
        view.press(char_key('q'));
        assert_eq!(
            (view.day, view.pair),
            (29, 0),
            "back on the one last viewed"
        );
    }

    fn drafting() -> View {
        let mut report = report();
        let mut plan = |id, day, name: &str, paired| {
            let mut event = crate::draft::tests::event(id, day, name);
            event.metrics.secs = 3_000.0;
            event.metrics.load = Some(40.0);
            event.paired = paired;
            report.events.push(event);
        };
        plan(1, 4, "Easy 50m", true);
        plan(2, 4, "Easy 50m", false);
        plan(3, 5, "Sub-T 4x6m", false);
        report.days[33] = Some(crate::data::Condition {
            fitness: 30.0,
            fatigue: 40.0,
            projected: true,
        });
        let report = report.drafted(&Default::default());
        let mut view = View::new(report, Settings::default());
        (view.focus, view.day) = (DAYS, 32);
        view
    }

    /// What is open over the dashboard.
    fn draw(view: &View) -> String {
        let mut buf = Buffer::empty(Rect::new(0, 0, 80, 40));
        view.draw_mode(&mut buf, Rect::new(0, 0, 80, 40));
        ui::text(&buf, false)
    }

    fn footer(view: &View) -> String {
        let lines = view.footer(80);
        lines
            .iter()
            .map(|l| {
                format!(
                    "{l}
"
                )
            })
            .collect()
    }

    #[test]
    fn deleting_dims_the_row_and_undo_restores_the_screen() {
        let mut view = drafting();
        let mut terminal = Terminal::new(TestBackend::new(100, 60)).unwrap();
        let mut look = |view: &mut View| {
            terminal
                .draw(|f| view.draw(f, &HashMap::new(), true))
                .unwrap();
            terminal.backend().buffer().clone()
        };
        view.press(char_key('d'));
        assert!(footer(&view).contains("locked"), "{}", footer(&view));
        view.press(char_key('j'));
        view.press(char_key('x'));
        let before = look(&mut view);
        view.press(char_key('d'));
        assert_eq!(view.report.weeks[4].plan.load, 80.0);
        let line = footer(&view);
        assert!(
            line.contains("DRAFT  1 change · load 120 → 80 · Form Sat -10 → -"),
            "{line}"
        );
        let plain: String = look(&mut view).content.iter().map(|c| c.symbol()).collect();
        assert!(
            plain.contains("- deleted") && !plain.contains("×2"),
            "{plain}"
        );
        view.press(char_key('u'));
        assert!(footer(&view).contains("Undone"));
        view.press(char_key('x'));
        assert_eq!(look(&mut view), before);
        view.press(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));
        assert_eq!(view.draft.changes.len(), 1);

        (view.focus, view.day) = (0, 28);
        view.press(char_key('d'));
        assert!(footer(&view).contains("1 already run, left as it is"));
        assert_eq!(view.report.weeks[4].plan.count, 1);
        view.replace(view.base.clone());
        assert_eq!(view.draft.changes.len(), 2, "a refresh keeps the draft");

        assert!(view.press(char_key('q')));
        assert!(view.press(char_key('q')), "unsent changes hold the door");
        assert!(footer(&view).contains("2 unsent changes"));
        view.press(key(KeyCode::Esc));
        type_keys(&mut view, "qq");
        assert!(!view.press(char_key('d')));
        view.mode = Mode::Normal;
        view.press(char_key('u'));
        assert_eq!((view.day, view.draft.changes.len()), (28, 1));
        view.press(char_key('u'));
        assert_eq!((view.day, view.pair), (32, 1), "undo goes to the change");
        assert!(view.press(char_key('q')));
        assert!(!view.press(char_key('q')));
    }

    fn sent(view: &View, error: Option<&str>, n: usize) -> Sent {
        let changes = view.draft.changes.iter().take(n);
        Sent {
            outcome: crate::api::Outcome {
                sent: changes.map(|(k, c)| (*k, c.clone())).collect(),
                error: error.map(Into::into),
            },
            journal: None,
        }
    }

    #[test]
    fn write_sends_once_after_checks_without_another_key() {
        use serde_json::json;
        let (api, requests) = crate::api::tests::stub(|request, body| {
            if request.starts_with("GET ") {
                return (200, json!([]));
            }
            let mut created = body.clone();
            created[0]["id"] = json!(9);
            (200, created)
        });
        let mut v = drafting();
        type_keys(&mut v, "yp:w\n");
        let Some(Job::Check(id, draft)) = v.job.take() else {
            panic!()
        };
        let mut t = Terminal::new(TestBackend::new(80, 24)).unwrap();
        t.draw(|f| v.draw(f, &HashMap::new(), true)).unwrap();
        assert!(screen(&t).contains("Checking what changed"));
        let conflicts = api.conflicts(&draft, &v.base.zones).unwrap();
        v.checked_for(id, Ok(conflicts));
        t.draw(|f| v.draw(f, &HashMap::new(), true)).unwrap();
        let sending = screen(&t);
        assert!(
            sending.contains("Sending 1 of 1") && !sending.contains("Send to Intervals.icu"),
            "{sending}"
        );
        let Some(Job::Send(changes)) = v.job.take() else {
            panic!()
        };
        v.checked_for(id, Ok(Conflicts::new()));
        v.press(key(KeyCode::Enter));
        assert!(v.job.is_none());
        let outcome = api.send_checked(&changes, &v.base.zones, |_| {});
        assert_eq!(outcome.error, None);
        assert!(v.sent(Sent {
            outcome,
            journal: None
        }));
        assert!(footer(&v).contains("Sent 1 change"));
        assert!(v.draft.changes.is_empty());
        assert_eq!(
            requests
                .lock()
                .unwrap()
                .iter()
                .filter(|(r, _)| r.starts_with("POST "))
                .count(),
            1
        );
    }

    #[test]
    fn manual_review_keeps_the_draft_until_enter() {
        for command in ["W", ":review\n"] {
            let mut v = drafting();
            type_keys(&mut v, "jd");
            type_keys(&mut v, command);
            let Some(Job::Check(id, _)) = v.job.take() else {
                panic!()
            };
            v.checked_for(id, Ok(Conflicts::new()));
            assert!(v.job.is_none());
            assert!(draw(&v).contains("Enter send"));
            v.press(key(KeyCode::Enter));
            assert!(matches!(v.job, Some(Job::Send(_))));
        }
    }

    #[test]
    fn sending_waits_for_the_check_and_for_every_conflict() {
        let mut view = drafting();
        for c in "jd:w".chars() {
            view.press(char_key(c));
        }
        view.press(key(KeyCode::Enter));
        assert!(matches!(view.job.take(), Some(Job::Check(..))));
        view.press(key(KeyCode::Enter));
        assert!(view.job.is_none(), "not before the check is in");
        let theirs = crate::draft::tests::event(2, 4, "Easy 60m");
        let plan = crate::workout::PlanKey::Sent(2);
        view.checked(Ok([(plan, Some(theirs))].into()));
        view.press(key(KeyCode::Enter));
        assert!(view.job.is_none(), "not over a conflict");
        let mut terminal = Terminal::new(TestBackend::new(80, 40)).unwrap();
        terminal
            .draw(|f| view.draw(f, &HashMap::new(), true))
            .unwrap();
        let plain = screen(&terminal);
        for text in ["there: Fri 12-04 Easy 60m", "o keep yours", "- deleted"] {
            assert!(plain.contains(text), "{text}\n{plain}");
        }
        view.press(char_key('o'));
        view.press(key(KeyCode::Enter));
        assert!(matches!(view.job.take(), Some(Job::Send(_))));
        view.press(key(KeyCode::Esc));
        assert!(
            matches!(view.mode, Mode::Review(_)),
            "stays up while sending"
        );
        let load = view.report.weeks[4].plan.load;
        assert!(view.sent(sent(&view, None, 1)));
        assert!(footer(&view).contains("Sent 1 change · :revert undoes it"));
        assert!(view.draft.changes.is_empty() && view.refresh == Refresh::Requested);
        assert_eq!(
            (view.base.weeks[4].plan.load, view.base.events.len()),
            (load, 2)
        );
        view.press(char_key('W'));
        assert!(footer(&view).contains("Nothing to send"));
    }

    #[test]
    fn a_partial_send_keeps_the_rest_and_quitting_can_send_first() {
        let mut view = drafting();
        for c in "jd".chars() {
            view.press(char_key(c));
        }
        view.go(33);
        for c in "dqqw".chars() {
            assert!(view.press(char_key(c)));
        }
        view.checked(Ok(Conflicts::new()));
        assert!(matches!(view.job.take(), Some(Job::Send(_))));
        assert!(
            view.sent(sent(&view, Some("no luck"), 1)),
            "stays when something is left"
        );
        let line = footer(&view);
        assert!(line.contains("DRAFT  1 change"), "{line}");
        assert!(
            line.contains("Sent 1 of 2 · no luck · the rest is still in your draft"),
            "{line}"
        );
        for c in ":wq".chars() {
            view.press(char_key(c));
        }
        view.press(key(KeyCode::Enter));
        view.checked(Err("Couldn't reach Intervals.icu".into()));
        view.job = None;
        view.press(key(KeyCode::Enter));
        assert!(
            matches!(view.job, Some(Job::Check(..))),
            "Enter checks again"
        );
        view.checked(Ok(Conflicts::new()));
        assert!(matches!(view.job.take(), Some(Job::Send(_))));
        assert!(!view.sent(sent(&view, None, 1)), "sent, so it quits");
    }

    fn type_keys(view: &mut View, keys: &str) {
        for c in keys.chars() {
            view.press(match c {
                '\n' => key(KeyCode::Enter),
                '\x1b' => key(KeyCode::Esc),
                c => char_key(c),
            });
        }
    }

    /// Day and name of every planned workout that isn't deleted.
    fn plans(view: &View) -> Vec<(usize, String)> {
        let days = view.report.calendar.iter().enumerate();
        days.flat_map(|(i, d)| d.plans.iter().map(move |p| (i, p)))
            .filter(|(_, p)| p.mark != crate::draft::Mark::Deleted)
            .map(|(i, p)| (i, p.session.name.clone()))
            .collect()
    }

    #[test]
    fn revert_refuses_to_replace_unsent_edits() {
        let mut v = big_week();
        type_keys(&mut v, "\nls+\n");
        let change = v.draft.changes.values().next().unwrap().clone();
        let at = Local::now();
        v.mode = Mode::Reverts(
            vec![journal::Entry {
                at,
                changes: vec![Change {
                    base: None,
                    now: change.base,
                }],
            }],
            0,
        );
        type_keys(&mut v, "\n");
        assert!(v.draft.changes.values().next().unwrap().now.is_some());
        assert!(footer(&v).contains("unsent edits"));
    }
    #[test]
    fn uppercase_paste_adds_a_separate_workout() {
        let mut v = big_week();
        type_keys(&mut v, "\nlyP");
        let plans = &v.report.calendar[v.day].plans;
        assert_eq!(plans.len(), 2);
        assert_eq!(plans[0].session.name, plans[1].session.name);
        assert_ne!(plans[0].key, plans[1].key);
        type_keys(&mut v, "u");
        assert_eq!(v.report.calendar[v.day].plans.len(), 1);
    }

    #[test]
    fn dashboard_quit_requires_two_consecutive_presses_in_half_a_second() {
        let mut v = big_week();
        let start = Instant::now();
        let q = char_key('q');
        let at = |ms| start + Duration::from_millis(ms);
        assert!(v.press_at(q, start));
        assert!(footer(&v).contains("again to quit"));
        assert!(v.expire_quit(at(501)));
        assert!(!footer(&v).contains("again to quit"));
        assert!(v.press_at(q, at(502)));
        assert!(v.press_at(q, at(1003)));
        assert!(v.press_at(key(KeyCode::Esc), at(1010)));
        assert!(v.press_at(q, at(1100)));
        assert!(v.press_at(char_key('j'), at(1110)));
        assert!(v.press_at(q, at(1150)));
        assert!(!v.press_at(q, at(1650)));
    }

    #[test]
    fn marked_days_footer_fits_and_space_keeps_the_first_mark() {
        let mut v = big_week();
        type_keys(&mut v, "V ");
        assert_eq!(v.focus, DAYS);
        for (input, days) in [("", 1), (" ", 1), ("ll", 1), (" ", 2), ("ll ", 3), (" ", 2)] {
            type_keys(&mut v, input);
            assert_eq!(v.selected_days().len(), days);
            assert!(v.footer(80).last().unwrap().width() <= 80, "{}", footer(&v));
        }
        type_keys(&mut v, "\x1b");
        assert!(v.selection.is_none());
    }

    #[test]
    fn new_workout_uses_every_selected_day_and_cancelling_restores_selection() {
        for (keys, days) in [
            ("v", vec![42, 43, 44, 45, 46, 47, 48]),
            ("\nvllllll", vec![42, 43, 44, 45, 46, 47, 48]),
            ("\nllllllvhhhhhh", vec![42, 43, 44, 45, 46, 47, 48]),
            ("V ll ll ", vec![42, 44, 46]),
            ("\nV ll ll l", vec![42, 44, 46]),
        ] {
            let mut v = big_week();
            v.shelve(Ok(crate::library::tests::library()));
            type_keys(&mut v, keys);
            let from = v.day;
            let original = plans(&v);
            type_keys(&mut v, "oeasy");
            assert!(
                draw(&v).contains(&format!("{} days", days.len())),
                "{}",
                draw(&v)
            );
            assert_eq!(v.day, from);
            assert!(v.draft.changes.is_empty());
            assert_eq!(plans(&v).len(), original.len() + days.len());
            type_keys(&mut v, "\x1b");
            assert_eq!(plans(&v), original);
            assert_eq!(v.selected_days(), days);
            type_keys(&mut v, "olong\n");
            assert!(v.selection.is_none());
            assert_eq!(v.draft.changes.len(), days.len());
            let got: Vec<_> = plans(&v)
                .into_iter()
                .filter(|(_, name)| name == "Long")
                .map(|(i, _)| i)
                .collect();
            assert_eq!(got, days);
            type_keys(&mut v, "u");
            assert_eq!(plans(&v), original);
            assert!(v.draft.changes.is_empty());
        }
    }

    #[test]
    fn empty_workout_also_respects_the_range() {
        for keys in ["O", "oempty\n"] {
            let mut v = big_week();
            let original = plans(&v);
            type_keys(&mut v, "\nvll");
            type_keys(&mut v, keys);
            type_keys(&mut v, "++\n");
            assert_eq!(v.draft.changes.len(), 3);
            assert_eq!(
                plans(&v)
                    .iter()
                    .filter(|(_, name)| name == "Easy 32m")
                    .count(),
                3
            );
            type_keys(&mut v, "u");
            assert_eq!(plans(&v), original);
        }
    }

    #[test]
    fn library_edits_names_inline_and_opens_workouts_with_enter_or_e() {
        let mut v = big_week();
        v.fetch = Refresh::Running;
        v.shelve(Ok(crate::library::tests::library()));
        type_keys(&mut v, "b");
        for (keys, name) in [
            ("a!", "Easy 45m!"),
            ("iPre ", "Pre Easy 45m"),
            ("cShort", "Short"),
        ] {
            type_keys(&mut v, keys);
            assert!(
                draw(&v)
                    .lines()
                    .any(|l| l.contains('▶') && l.contains(name)),
                "{}",
                draw(&v)
            );
            type_keys(&mut v, "\n");
            assert!(draw(&v).contains(&format!("After · {name}")));
            type_keys(&mut v, "\x1b");
            assert!(v.job.is_none());
        }
        for keys in ["\n", "e"] {
            type_keys(&mut v, keys);
            let w = v.writing.take().unwrap();
            assert!(w.text.starts_with("name: Easy 45m"));
            v.written(w, Ok(None));
        }
    }

    #[test]
    fn library_paste_previews_new_names_and_leaves_the_calendar_register_alone() {
        let mut v = big_week();
        v.fetch = Refresh::Running;
        v.shelve(Ok(crate::library::tests::library()));
        type_keys(&mut v, "\nybp");
        assert!(draw(&v).contains("Nothing yanked"));
        type_keys(&mut v, "y\x1bbp");
        assert!(draw(&v).contains("Easy 45m (copy)"));
        type_keys(&mut v, "l");
        assert!(draw(&v).contains("into Workouts") && !draw(&v).contains("(copy)"));
        type_keys(&mut v, "\x1b");
        v.press(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
        type_keys(&mut v, "yp");
        assert!(v.job.is_none());
        assert!(draw(&v).contains("Paste 2 templates into Singles"));
        type_keys(&mut v, "\n");
        let Some(Job::PasteTemplates(paste)) = v.job.take() else {
            panic!()
        };
        assert_eq!(paste.folder, 7);
        assert_eq!(paste.events[0].name, "Easy 45m (copy)");
        assert_eq!(paste.events[1].name, "Hills");
        assert!(
            paste
                .events
                .iter()
                .all(|e| matches!(e.key, crate::workout::PlanKey::New(_)))
        );
        v.managed(Ok("Saved".into()));
        let mut library = crate::library::tests::library();
        let mut saved = paste.events[0].clone();
        saved.key = crate::workout::PlanKey::Sent(42);
        library[1].workouts.push(saved);
        v.fetch = Refresh::Running;
        v.shelve(Ok(library));
        assert!(
            draw(&v)
                .lines()
                .any(|l| l.contains("▶") && l.contains("(copy)"))
        );
        type_keys(&mut v, "p");
        assert!(draw(&v).contains("(copy 2)"));
        type_keys(&mut v, "\x1b\x1bp");
        assert_eq!(v.draft.changes.len(), 1);
        assert_eq!(
            plans(&v)
                .iter()
                .filter(|(_, n)| n == "Recovery 20m")
                .count(),
            2
        );
    }

    #[test]
    fn picker_keeps_filter_in_place_and_name_is_editable_from_days() {
        let mut v = big_week();
        v.shelve(Ok(crate::library::tests::library()));
        type_keys(&mut v, "o");
        let target = |v: &View, expected: &str| {
            let text = draw(v);
            assert!(text.contains("Ctrl-J/Ctrl-K"), "{text}");
            text.lines()
                .position(|l| l.contains("Ctrl-F target") && l.contains(expected))
                .unwrap()
        };
        let y = target(&v, "● All");
        let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        v.press(ctrl('f'));
        assert_eq!(target(&v, "● Pace"), y);
        type_keys(&mut v, "noresults");
        v.press(ctrl('f'));
        assert_eq!(target(&v, "● Power"), y);
        type_keys(&mut v, "\x1b\nn!");
        assert!(draw(&v).contains("Recovery 20m!"), "{}", draw(&v));
        type_keys(&mut v, "\n");
        assert_eq!(v.draft.changes.len(), 1);
        type_keys(&mut v, "u");
        assert!(v.draft.changes.is_empty());
    }

    #[test]
    fn library_preview_scrolls_in_both_lists_without_moving_the_cursor() {
        for open in ["b", "o"] {
            let mut v = library_week();
            type_keys(&mut v, open);
            let render = |v: &mut View, h| {
                let mut t = Terminal::new(TestBackend::new(80, h)).unwrap();
                t.draw(|f| v.draw(f, &HashMap::new(), true)).unwrap();
                screen(&t)
            };
            let full = render(&mut v, 24);
            assert!(
                full.contains("Warmup") && full.contains("intensity=cooldown"),
                "{full}"
            );
            assert!(!full.contains("Ctrl-D/Ctrl-U"));
            let top = render(&mut v, 15);
            assert!(
                top.contains("Warmup") && top.contains("Ctrl-D/Ctrl-U"),
                "{top}"
            );
            assert!(!top.contains("intensity=cooldown"));
            let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
            for _ in 0..10 {
                v.press(ctrl('d'));
            }
            let end = render(&mut v, 15);
            assert!(
                end.contains("intensity=cooldown") && !end.contains("Warmup"),
                "{end}"
            );
            v.press(ctrl('u'));
            assert_ne!(render(&mut v, 15), end);
            v.press(ctrl('j'));
            assert!(render(&mut v, 15).contains("Warmup"));
            v.press(ctrl('k'));
            let restored = render(&mut v, 15);
            assert!(
                restored.contains("Sub-T 1x6m · 31m")
                    && restored.contains("1-4/7")
                    && restored.contains("Warmup"),
                "{restored}"
            );
            assert!(v.draft.changes.is_empty());
        }
    }

    fn library_week() -> View {
        let mut v = big_week();
        let mut folders = crate::library::tests::library();
        let runs = &mut folders[1].workouts;
        let base = runs[0].clone();
        runs.clear();
        for n in 1..=4 {
            let mut e=base.with_text(format!("Warmup\n- 12m 70% Pace intensity=warmup\n\n{n}x\n- 6m 94% Pace\n- 1m 60% Pace\n\nCooldown\n- 12m 70% Pace intensity=cooldown"),&v.base.zones);
            e.name = format!("Sub-T {n}x6m");
            e.key = crate::workout::PlanKey::Sent(10 + n);
            runs.push(e);
        }
        runs.push(base);
        v.fetch = Refresh::Running;
        v.shelve(Ok(folders));
        v
    }

    #[test]
    fn library_selection_supports_ranges_individual_marks_and_filtered_all() {
        let mut v = library_week();
        type_keys(&mut v, "bvjjk");
        assert!(draw(&v).contains("2 marked"));
        type_keys(&mut v, "e");
        let w = v.writing.take().unwrap();
        assert_eq!(w.text.matches("### workout").count(), 2);
        assert!(w.text.contains("Sub-T 1x6m") && w.text.contains("Sub-T 2x6m"));
        v.written(w, Ok(None));
        type_keys(&mut v, "\x1bVjj E");
        let w = v.writing.take().unwrap();
        assert!(w.text.contains("Sub-T 2x6m") && w.text.contains("Sub-T 4x6m"));
        assert!(!w.text.contains("Sub-T 3x6m"));
        v.written(w, Ok(None));
        type_keys(&mut v, "/Sub-T\n");
        assert!(draw(&v).contains("4 shown · 0 marked"));
        let all = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL);
        v.press(all);
        assert!(draw(&v).contains("4 marked"));
        v.press(all);
        assert!(draw(&v).contains("0 marked"));
        v.press(all);
        type_keys(&mut v, "\n");
        assert_eq!(
            v.writing
                .take()
                .unwrap()
                .text
                .matches("### workout")
                .count(),
            4
        );
        assert!(v.job.is_none());
    }

    #[test]
    fn invalid_bulk_text_keeps_every_original_and_only_changed_rows_are_sent() {
        let mut v = library_week();
        type_keys(&mut v, "bvjjje");
        let w = v.writing.take().unwrap();
        assert!(!w.text.contains("date:"));
        let edited = w.text.replacen(
            "12m 70% Pace intensity=warmup",
            "9m 70% Pace intensity=warmup",
            3,
        );
        v.written(w, Ok(Some(edited.replace("4x\n", "100x\n"))));
        assert!(footer(&v).contains("Workout 4"), "{}", footer(&v));
        type_keys(&mut v, "\ne");
        assert!(v.job.is_none());
        let w = v.writing.take().unwrap();
        assert!(w.text.contains("100x\n"));
        v.written(w, Ok(Some(edited)));
        assert!(draw(&v).contains("3 changed"));
        assert!(v.job.is_none());
        type_keys(&mut v, "\n");
        let Some(Job::Manage(crate::library::manage::Change::Update(pairs))) = v.job.take() else {
            panic!()
        };
        assert_eq!(pairs.len(), 3);
        for (old, new) in pairs {
            assert_eq!(old.event.key, new.key);
            assert_eq!(old.event.metrics.secs - new.metrics.secs, 180.);
            assert!(new.description.ends_with("12m 70% Pace intensity=cooldown"));
        }
        assert!(v.draft.changes.is_empty());
    }

    #[test]
    fn edit_pasted_copies_before_saving_and_keep_edits_across_folder_switches() {
        let mut v = library_week();
        type_keys(&mut v, "bvjjjype");
        let w = v.writing.take().unwrap();
        assert_eq!(w.text.matches("(copy)").count(), 4);
        let text = w.text.replace(
            "12m 70% Pace intensity=warmup",
            "8m 70% Pace intensity=warmup",
        );
        v.written(w, Ok(Some(text)));
        assert!(draw(&v).contains("After · Sub-T"));
        type_keys(&mut v, "l");
        assert!(draw(&v).contains("into Workouts"));
        assert!(v.job.is_none());
        type_keys(&mut v, "\n");
        let Some(Job::PasteTemplates(paste)) = v.job.take() else {
            panic!()
        };
        assert_eq!(paste.folder, 8);
        assert_eq!(paste.events.len(), 4);
        for e in paste.events {
            assert!(e.description.contains("- 8m 70% Pace intensity=warmup"));
            assert!(!e.name.contains("(copy)"));
        }
        assert!(
            v.library.as_ref().unwrap()[1].workouts[0]
                .description
                .contains("- 12m 70% Pace intensity=warmup")
        );
        assert!(v.draft.changes.is_empty());
    }

    #[test]
    fn library_history_survives_restart_checks_conflicts_and_restores_selected_templates() {
        use crate::library::manage::{Change, Item};
        let mut v = library_week();
        let mut folders = v.library.take().unwrap();
        let folder = &mut folders[1];
        let item = |e: crate::workout::PlanEvent| Item {
            folder: 7,
            name: "Singles".into(),
            event: e,
        };
        let old = item(folder.workouts[0].clone());
        folder.workouts[0].name = "Edited".into();
        v.remember_library(vec![(old.clone(), Some(folder.workouts[0].clone()))]);
        let removed = folder
            .workouts
            .drain(1..3)
            .map(|e| (item(e), None))
            .collect();
        v.remember_library(removed);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("local.json");
        v.local.save(&path).unwrap();
        v.local = crate::local::Local::load(&path).unwrap();
        v.library = Some(folders);
        type_keys(&mut v, "bu ");
        assert!(draw(&v).contains("Restore as new"));
        type_keys(&mut v, "\n");
        assert!(v.job.is_none() && footer(&v).contains("confirm restore"));
        type_keys(&mut v, "\n");
        let Some(Job::Manage(Change::Restore(items))) = v.job.take() else {
            panic!()
        };
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].event.name, "Sub-T 3x6m");
        v.managed(Ok("Restored".into()));
        v.fetch = Refresh::Idle;
        type_keys(&mut v, "uh");
        assert!(draw(&v).contains("Saved · Edited"));
        type_keys(&mut v, "\n\n");
        let Some(Job::Manage(Change::Update(pairs))) = v.job.take() else {
            panic!()
        };
        assert!(pairs[0].1.same(&old.event));
        v.managed(Ok("Reverted".into()));
        v.fetch = Refresh::Idle;
        v.library.as_mut().unwrap()[1].workouts[0].name = "Elsewhere".into();
        type_keys(&mut v, "uh\n\n");
        assert!(footer(&v).contains("changed or missing"));
        assert!(v.job.is_none() && v.draft.changes.is_empty());
    }

    #[test]
    fn manage_library_from_overview_and_review_only_filtered_templates() {
        let mut v = big_week();
        v.fetch = Refresh::Running;
        v.shelve(Ok(crate::library::tests::library()));
        assert!(footer(&v).contains("b library"));
        type_keys(&mut v, "b");
        assert!(draw(&v).contains("Run library"));
        assert!(!draw(&v).contains("Sherman"));
        let filter = KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL);
        let filter_y = |v: &View| {
            draw(v)
                .lines()
                .position(|l| l.contains("Ctrl-F target"))
                .unwrap()
        };
        let y = filter_y(&v);
        v.press(filter);
        assert!(draw(&v).contains("● Pace"));
        v.press(filter);
        assert_eq!(filter_y(&v), y);
        let text = draw(&v);
        assert!(
            text.contains("● Power") && text.contains("Hills") && !text.contains("Easy 45m"),
            "{text}"
        );
        assert!(footer(&v).contains("Ctrl-J/Ctrl-K"), "{}", footer(&v));
        type_keys(&mut v, "Vd\n");
        assert!(v.job.is_none() && draw(&v).contains("permanently"));
        type_keys(&mut v, "\x1bdD");
        let Some(Job::Manage(crate::library::manage::Change::Remove(items))) = v.job.take() else {
            panic!()
        };
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].event.name, "Hills");
        v.managed(Err("Did not send".into()));
        v.fetch = Refresh::Idle;
        type_keys(&mut v, "n!\n\n");
        let Some(Job::Manage(crate::library::manage::Change::Update(edit))) = v.job.take() else {
            panic!()
        };
        assert_eq!(edit[0].1.name, "Hills!");
        v.managed(Ok("saved".into()));
        v.fetch = Refresh::Idle;
        type_keys(&mut v, "e");
        let writing = v.writing.take().unwrap();
        let text = writing.text.replace("8x", "6x");
        v.written(writing, Ok(Some(text)));
        assert!(draw(&v).contains("6x"));
        type_keys(&mut v, "\x1bo");
        let writing = v.writing.take().unwrap();
        v.written(
            writing,
            Ok(Some("name: New hills\n\n- 15m 70% Pace\n".into())),
        );
        assert!(draw(&v).contains("Save to library"));
        type_keys(&mut v, "\n");
        assert!(matches!(v.job.take(), Some(Job::Save(_))));
        v.saved(Ok(()));
        assert!(matches!(v.mode, Mode::Manage(_)));
        assert!(v.draft.changes.is_empty());
    }
    #[test]
    fn sparse_selection_pastes_edits_and_deletes_only_marked_days() {
        let mut v = big_week();
        type_keys(&mut v, "\nyVll ll ");
        assert_eq!(v.targets().0.len(), 3);
        assert!(footer(&v).contains("3 days"));
        let mut t = Terminal::new(TestBackend::new(80, 24)).unwrap();
        for cards in [true, false] {
            v.settings.cards = cards;
            t.draw(|f| v.draw(f, &HashMap::new(), true)).unwrap();
            let text = screen(&t);
            assert!(text.contains("◆Fri"), "{text}");
        }
        type_keys(&mut v, "p");
        let mut keys = std::collections::BTreeSet::new();
        for (i, d) in v.report.calendar[42..49].iter().enumerate() {
            assert_eq!(d.plans.len(), 1 + usize::from([0, 2, 4].contains(&i)));
            for plan in &d.plans {
                assert!(keys.insert(plan.key));
            }
        }
        type_keys(&mut v, "u");
        assert!(v.draft.changes.is_empty());
        v.go(42);
        type_keys(&mut v, "Vll ll d");
        assert_eq!(v.draft.changes.len(), 3);
        type_keys(&mut v, "u");
        v.go(42);
        type_keys(&mut v, "Vll ll E");
        let writing = v.writing.take().unwrap();
        assert_eq!(writing.text.matches("### workout").count(), 3);
        assert!(!writing.text.contains("Sub-T"));
        let text = writing.text.replace("name: ", "name: Edited ");
        v.written(writing, Ok(Some(text)));
        type_keys(&mut v, "\n");
        assert_eq!(v.draft.changes.len(), 3);
        type_keys(&mut v, "u");
        assert!(v.draft.changes.is_empty());
    }
    #[test]
    fn calendar_and_library_use_the_same_editor_and_review_keys() {
        for (selection, calendar) in [("\nvll", true), ("bvjj", false)] {
            for open in ["e", "E", "\n"] {
                let mut v = library_week();
                type_keys(&mut v, selection);
                type_keys(&mut v, open);
                let w = v.writing.take().unwrap();
                assert_eq!(w.text.matches("### workout").count(), 3);
                assert_eq!(
                    w.text.matches("date:").count(),
                    if calendar { 3 } else { 0 }
                );
                v.written(w, Ok(None));
                type_keys(&mut v, open);
                let w = v.writing.take().unwrap();
                assert_eq!(w.text.matches("### workout").count(), 3);
                let edited = w.text.replace("name: ", "name: Revised ");
                v.written(w, Ok(Some(edited)));
                let review = draw(&v);
                for label in [
                    "3 changed",
                    "Before",
                    "After",
                    "j/k inspect",
                    "e edit",
                    "Esc cancel",
                ] {
                    assert!(review.contains(label), "{label} in {review}");
                }
                if !calendar {
                    assert!(review.contains("Steps unchanged"));
                    assert_eq!(review.matches("intensity=warmup").count(), 1);
                }
                type_keys(&mut v, "jue");
                let w = v.writing.take().unwrap();
                assert_eq!(w.text.matches("name: Revised ").count(), 2);
                assert!(
                    !w.text
                        .split("### workout 2")
                        .nth(1)
                        .unwrap()
                        .split("### workout 3")
                        .next()
                        .unwrap()
                        .contains("Revised")
                );
                v.written(w, Ok(None));
                assert!(draw(&v).contains("2 changed"));
                type_keys(&mut v, "\x1b");
                assert!(v.draft.changes.is_empty() && v.job.is_none());
                type_keys(&mut v, "e");
                let original = v.writing.take().unwrap();
                assert!(!original.text.contains("Revised"));
                assert_eq!(original.text.matches("### workout").count(), 3);
            }
        }
    }

    #[test]
    fn bulk_edit_reopens_at_the_error_then_follows_changes_across_untouched_rows() {
        for selection in ["bvjje", "\nvlle"] {
            let mut v = library_week();
            type_keys(&mut v, selection);
            let w = v.writing.take().unwrap();
            let mut rows = w
                .text
                .split("### workout ")
                .skip(1)
                .map(|s| format!("### workout {s}"))
                .collect::<Vec<_>>();
            for i in [0, 2] {
                rows[i] = rows[i].replace("name: ", "name: Revised ");
            }
            let valid = rows.concat();
            rows[2] = rows[2]
                .lines()
                .map(|line| {
                    if line.starts_with("name:") {
                        "name: "
                    } else {
                        line
                    }
                })
                .collect::<Vec<_>>()
                .join("\n");
            let invalid = rows.concat().replace('\n', "\r\n");
            let line = invalid.lines().position(|s| s == "name: ").unwrap() + 1;
            v.written(w, Ok(Some(invalid.clone())));
            let review = draw(&v);
            assert!(review.contains(&format!("fix line {line}")), "{review}");
            assert!(review.contains(&format!("▶ {line:>3}  name:")));
            type_keys(&mut v, "\ne");
            assert!(v.draft.changes.is_empty() && v.job.is_none());
            let w = v.writing.take().unwrap();
            assert_eq!(w.line, line);
            assert_eq!(w.text, invalid);
            v.written(w, Ok(Some(valid.clone())));
            assert!(draw(&v).contains("2 changed"));
            let third = valid.lines().position(|s| s == "### workout 3").unwrap() + 1;
            for (input, expected) in [("]e", third), ("]e", 1), ("[e", third)] {
                type_keys(&mut v, input);
                let w = v.writing.take().unwrap();
                assert_eq!(w.line, expected);
                assert_eq!(w.text, valid);
                v.written(w, Ok(None));
            }
            type_keys(&mut v, "?");
            assert!(v.help.is_some());
            type_keys(&mut v, "\x1b\x1b");
            assert!(v.draft.changes.is_empty() && v.job.is_none());
        }
    }

    #[test]
    fn switching_to_library_and_back_keeps_calendar_draft_and_undo_intact() {
        let mut v = library_week();
        let original = plans(&v);
        type_keys(&mut v, "\nvlle");
        let w = v.writing.take().unwrap();
        let calendar = w.text.replace("name: ", "name: Scheduled ");
        v.written(w, Ok(Some(calendar.clone())));
        assert!(draw(&v).contains("Enter apply to draft"));
        type_keys(&mut v, "\n");
        let drafted = plans(&v);
        assert_eq!(v.draft.changes.len(), 3);

        type_keys(&mut v, "bvje");
        let w = v.writing.take().unwrap();
        assert!(!w.text.contains("date:") && !w.text.contains("Scheduled"));
        let templates = w.text.replace("name: ", "name: Template ");
        v.written(w, Ok(Some(templates)));
        let review = draw(&v);
        assert!(review.contains("2 changed") && review.contains("Enter save changes"));
        type_keys(&mut v, "\x1b\x1b\x1b");
        assert!(matches!(v.mode, Mode::Normal));
        assert_eq!(plans(&v), drafted);
        assert!(v.job.is_none());

        type_keys(&mut v, "vhhe");
        let w = v.writing.take().unwrap();
        assert_eq!(w.text, calendar);
        v.written(w, Ok(None));
        type_keys(&mut v, "\x1bu");
        assert!(v.draft.changes.is_empty());
        assert_eq!(plans(&v), original);
    }

    #[test]
    fn calendar_review_scrolls_and_accepts_sparse_edits_as_one_change() {
        let mut v = big_week();
        type_keys(&mut v, "\nVll ll e");
        let w = v.writing.take().unwrap();
        assert_eq!(w.text.matches("### workout").count(), 3);
        let text = w.text.replace("name: ", "name: Revised ").replace(
            "\n\n### workout 2",
            &format!("{}\n### workout 2", "\n- 1m 70% Pace".repeat(20)),
        );
        v.written(w, Ok(Some(text)));
        let mut t = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let mut render = |v: &mut View| {
            t.draw(|f| v.draw(f, &HashMap::new(), true)).unwrap();
            screen(&t)
        };
        let before = render(&mut v);
        assert!(
            before.contains("Ctrl-D") && before.contains("Before"),
            "{before}"
        );
        v.press(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
        let scrolled = render(&mut v);
        assert!(!scrolled.contains("Before"));
        v.press(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(render(&mut v), before);
        type_keys(&mut v, "\n");
        let revisions = plans(&v)
            .into_iter()
            .filter_map(|(day, name)| name.starts_with("Revised").then_some(day))
            .collect::<Vec<_>>();
        assert_eq!(revisions, [42, 44, 46]);
        type_keys(&mut v, "u");
        assert!(v.draft.changes.is_empty() && v.job.is_none());
    }

    #[test]
    fn five_distinct_workouts_are_reviewed_and_applied_together() {
        let mut v = big_week();
        v.base
            .events
            .retain(|e| !matches!(e.key, crate::workout::PlanKey::Sent(18 | 20)));
        v.redraft();
        type_keys(&mut v, "VE");
        let writing = v.writing.take().unwrap();
        assert_eq!(writing.text.matches("### workout").count(), 5);
        let text = writing
            .text
            .replace("name: ", "name: Next ")
            .replace("45m 71", "50m 71");
        v.written(writing, Ok(Some(text.replace("8x\n", "100x\n"))));
        assert!(v.draft.changes.is_empty());
        assert!(footer(&v).contains("Workout 5"), "{}", footer(&v));
        type_keys(&mut v, "E");
        let retry = v.writing.take().unwrap();
        assert!(retry.text.contains("100x"));
        v.written(retry, Ok(Some(text)));
        type_keys(&mut v, "j");
        let mut t = Terminal::new(TestBackend::new(80, 24)).unwrap();
        t.draw(|f| v.draw(f, &HashMap::new(), true)).unwrap();
        let screen_text = screen(&t);
        for title in [
            "5 workouts",
            "5 changed",
            "Next Sub-T 3x8m",
            "Next Recovery",
            "Next Easy",
            "Next Sub-T 4x6m",
            "Next Sub-T 8x3m",
        ] {
            assert!(screen_text.contains(title), "{title} · {screen_text}");
        }
        assert!(v.draft.changes.is_empty());
        type_keys(&mut v, "sC7");
        t.draw(|f| v.draw(f, &HashMap::new(), true)).unwrap();
        assert!(screen(&t).contains("▶7"));
        type_keys(&mut v, "\n\n");
        assert!(draw(&v).contains("7x8m"));
        type_keys(&mut v, "u");
        assert!(draw(&v).contains("4 changed"));
        type_keys(&mut v, "\n");
        assert_eq!(v.draft.changes.len(), 4);
        type_keys(&mut v, "u");
        assert!(v.draft.changes.is_empty());
    }
    #[test]
    fn mode_colours_follow_the_theme_in_a_small_terminal() {
        for theme in crate::theme::Theme::ALL {
            let mut view = big_week();
            view.settings.theme = theme;
            let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
            let mut colours = vec![];
            for (input, label) in [
                ("", "NORMAL"),
                ("\nlv", "VISUAL"),
                ("\x1bs", "STEP"),
                ("v3r", "SET"),
                ("\nW", "REVIEW"),
                ("\x1bqq", "QUIT"),
            ] {
                type_keys(&mut view, input);
                terminal
                    .draw(|f| view.draw(f, &HashMap::new(), true))
                    .unwrap();
                let buf = terminal.backend().buffer();
                let text = screen(&terminal);
                let row = text
                    .lines()
                    .position(|line| line.trim_start().starts_with(label))
                    .unwrap_or_else(|| panic!("{theme:?} {label} {text}"));
                let badge = &buf[(1, row as u16)];
                assert_ne!(badge.bg, Color::Reset);
                assert_ne!(badge.fg, badge.bg);
                if label == "NORMAL" {
                    assert_eq!(row, 23);
                }
                if label == "REVIEW" {
                    assert!(!text.contains(":w review"));
                }
                if label != "SET" {
                    assert!(!colours.contains(&badge.bg));
                    colours.push(badge.bg);
                }
            }
        }
    }

    #[test]
    fn a_yanked_week_lands_weekday_to_weekday_every_time() {
        let mut view = drafting();
        (view.focus, view.day) = (0, 28);
        type_keys(&mut view, "Vyj");
        assert!(view.selection.is_none(), "a yank ends the selection");
        let before = plans(&view);
        type_keys(&mut view, "p.");
        let mut want = before.clone();
        for (day, name) in &before {
            want.extend([(day + 7, name.clone()), (day + 7, name.clone())]);
        }
        let (mut got, mut want) = (plans(&view), want);
        got.sort();
        want.sort();
        assert_eq!(got, want, "twice, next to each other, the finished one too");
        assert!(view.report.calendar[39].plans.iter().all(|p| !p.locked));
        type_keys(&mut view, "uu");
        assert!(view.draft.changes.is_empty());

        type_keys(&mut view, "jjjj");
        assert_eq!(view.day / 7, 0, "wraps from the last week");
        type_keys(&mut view, "kVkk");
        assert_eq!(view.span(), (42, 62));
        type_keys(&mut view, "\x1b");
        view.go(21);
        type_keys(&mut view, "Vjyjjjjjp");
        assert_eq!(view.day / 7, 0);
        assert_eq!(
            view.draft.changes.len(),
            3,
            "both weeks fit from the first one on"
        );
        type_keys(&mut view, "ukp");
        assert!(footer(&view).contains("Past the loaded weeks"));
        assert!(view.draft.changes.is_empty(), "all or nothing");
    }

    #[test]
    fn days_are_selected_across_weeks_and_moved_as_one_step() {
        let mut view = drafting();
        type_keys(&mut view, "p");
        assert!(footer(&view).contains("Nothing yanked"));
        // Friday to Saturday, with a finished workout among them.
        type_keys(&mut view, "vl");
        assert_eq!(view.span(), (32, 33));
        type_keys(&mut view, "[h");
        assert_eq!(
            view.span(),
            (25, 32),
            "runs across the week boundary, either way"
        );
        type_keys(&mut view, "]lmj");
        assert!(
            footer(&view).contains("Moving 2 workouts"),
            "{}",
            footer(&view)
        );
        type_keys(&mut view, "jL");
        assert_eq!(
            plans(&view)[1..],
            [(41, "Easy 50m".into()), (42, "Sub-T 4x6m".into())]
        );
        type_keys(&mut view, "\x1b");
        assert!(view.draft.changes.is_empty() && view.day == 33);

        view.go(33);
        type_keys(&mut view, "mh\n");
        assert_eq!((view.day, view.pair), (32, 2), "the cursor goes along");
        assert_eq!(view.draft.changes.len(), 1);
        type_keys(&mut view, "u");
        assert_eq!((view.day, view.draft.changes.len()), (33, 0));
        type_keys(&mut view, "mHHHHH");
        assert!(footer(&view).contains("Past the loaded weeks"));
        type_keys(&mut view, "\n");
        assert_eq!(view.day, 5);

        view.go(32);
        type_keys(&mut view, "m");
        assert!(footer(&view).contains("locked · y still copies it"));
        type_keys(&mut view, "ylljp");
        assert!(plans(&view).contains(&(28, "Easy 50m".into())));
    }

    /// A view on the week of 2026-12-14 as it was before its deload, two weeks from now.
    fn big_week() -> View {
        let mut report = report();
        report.zones.threshold = Some(3.125);
        report.events = crate::adjust::tests::big_week();
        let mut view = View::new(report.drafted(&Default::default()), Settings::default());
        (view.focus, view.day) = (0, 42);
        view
    }

    #[test]
    fn confirmed_library_change_offers_a_separate_calendar_draft() {
        use serde_json::json;
        let (api, log) = crate::api::tests::stub(|req, _| match req {
            "GET folders" => (
                200,
                json!([{"id":7,"type":"FOLDER","name":"Runs","children":[{"id":41,"type":"Run","name":"Easy","description":"- 20m 70% Pace"}]}]),
            ),
            "PUT workouts/41" => (200, json!({})),
            _ => (404, json!({})),
        });
        let mut v = big_week();
        v.fetch = Refresh::Running;
        v.shelve(Ok(api.library(&v.base.zones).unwrap()));
        type_keys(&mut v, "\noEasy\nbcNew easy\n\n");
        assert!(v.job.is_some());
        let (tx, rx) = mpsc::channel();
        let api = Arc::new(api);
        start(&mut v, &api, &tx);
        let Message::Managed(result, confirmed) =
            rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap()
        else {
            panic!()
        };
        assert!(result.is_ok());
        v.managed(result);
        v.offer_calendar_updates(&confirmed);
        v.remember_library(confirmed);
        let mut t = Terminal::new(TestBackend::new(80, 24)).unwrap();
        t.draw(|f| v.draw(f, &HashMap::new(), true)).unwrap();
        let review = screen(&t);
        assert!(
            review.contains("Linked workouts")
                && review.contains("New easy")
                && review.contains("Space toggle"),
            "{review}"
        );
        type_keys(&mut v, "\x1b");
        assert!(draw(&v).contains("Run library"));
        assert!(!plans(&v).iter().any(|(_, name)| name == "New easy"));
        start(&mut v, &api, &tx);
        let Message::Library(folders) = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap()
        else {
            panic!()
        };
        v.shelve(folders);
        type_keys(&mut v, "u");
        assert!(draw(&v).contains("Library history"));
        let requests = log.lock().unwrap();
        assert_eq!(requests.len(), 4);
        assert!(
            requests
                .iter()
                .all(|(r, _)| r == "GET folders" || r == "PUT workouts/41")
        );
    }

    #[test]
    fn template_updates_are_opt_in_and_skip_independent_and_custom_plans() {
        let mut v = library_week();
        let source = v.library.as_ref().unwrap()[1].workouts[0].clone();
        let mut next = source.with_text(source.description.replace("12m", "9m"), &v.base.zones);
        next.name = "Short".into();
        let records = [(
            crate::library::manage::Item {
                folder: 7,
                name: "Singles".into(),
                event: source.clone(),
            },
            Some(next),
        )];
        type_keys(&mut v, "\nvlloSub-T 1x6m\n");
        let linked = v
            .draft
            .changes
            .values()
            .filter_map(|c| c.now.clone())
            .collect::<Vec<_>>();
        assert_eq!(linked.len(), 3);
        assert!(linked.iter().all(|e| v.local.template(e) == Some(11)));
        let mut changed = linked[0].clone();
        changed.name = "Personal".into();
        let independent = crate::planner::copy(
            &linked[1],
            crate::workout::PlanKey::New(uuid::Uuid::new_v4()),
        );
        v.edit(vec![
            (changed.key, Some(changed)),
            (independent.key, Some(independent)),
        ]);
        let original = plans(&v);
        v.offer_calendar_updates(&records);
        assert!(draw(&v).contains("0/2 selected"), "{}", footer(&v));
        type_keys(&mut v, "\n");
        assert!(draw(&v).contains("0/2 selected"));
        type_keys(&mut v, " \x1b");
        assert_eq!(plans(&v), original);
        v.offer_calendar_updates(&records);
        type_keys(&mut v, "j \n");
        assert_eq!(
            plans(&v).iter().filter(|(_, name)| name == "Short").count(),
            1
        );
        assert!(v.job.is_none());
        type_keys(&mut v, "u");
        assert_eq!(plans(&v), original);
        let mut sent = linked[1].clone();
        let crate::workout::PlanKey::New(uid) = sent.key else {
            panic!()
        };
        sent.key = crate::workout::PlanKey::Sent(456);
        sent.uid = Some(uid);
        assert_eq!(v.local.template(&sent), Some(11));
    }

    #[test]
    fn compare_columns_are_independent_and_outlook_skips_matched_plans() {
        let mut v = drafting();
        assert!(
            v.footer(120)
                .last()
                .unwrap()
                .to_string()
                .contains("c compare  B block")
        );
        v.report.weeks[4].actual.load = 65.;
        type_keys(&mut v, ":compare\n  ");
        let text = draw(&v);
        assert!(text.contains("Outlook") && text.contains("145"), "{text}");
        type_keys(&mut v, "hjj");
        assert!(draw(&v).contains("07 Dec") && draw(&v).contains("Outlook"));
        type_keys(&mut v, "\n");
        assert_eq!(v.day, 35);
        assert!(v.draft.changes.is_empty());
        type_keys(&mut v, "c\x1b");
        assert_eq!(v.day, 35);
    }

    #[test]
    fn smart_adjustments_stack_in_one_review_and_preserve_unmatched_workouts() {
        let mut v = library_week();
        let original = plans(&v);
        type_keys(&mut v, ":warmup 10m\n:cooldown 8m\n:reps -1\n");
        assert!(draw(&v).contains("3 changed"), "{}", footer(&v));
        type_keys(&mut v, "e");
        let w = v.writing.take().unwrap();
        assert!(w.text.contains("2x\n- 8m 95-97% Pace") && w.text.contains("Warmup\n- 10m"));
        assert_eq!(w.text.matches("Cooldown\n- 8m").count(), 3);
        v.written(w, Ok(None));
        assert!(v.draft.changes.is_empty());
        type_keys(&mut v, "\n");
        assert_eq!(v.draft.changes.len(), 3);
        type_keys(&mut v, "u");
        assert_eq!(plans(&v), original);
        type_keys(&mut v, "bvjj:warmup 7m\n");
        assert!(draw(&v).contains("3 changed"));
        type_keys(&mut v, ":reps 0\n");
        assert!(draw(&v).contains("count from 1 to 99"));
        type_keys(&mut v, "\x1b:reps +2\ne");
        let w = v.writing.take().unwrap();
        assert_eq!(w.text.matches("7m 70% Pace intensity=warmup").count(), 3);
        assert!(w.text.contains("5x\n- 6m"));
        v.written(w, Ok(None));
        type_keys(&mut v, "\x1b");
        assert!(v.job.is_none() && v.draft.changes.is_empty());
    }

    #[test]
    fn impact_follows_the_draft_and_uses_sunday_even_on_rest_days() {
        let mut v = big_week();
        v.base.forecast = vec![None; v.base.days.len()];
        v.base.forecast[48] = Some(crate::data::Condition {
            fitness: 60.,
            fatigue: 70.,
            projected: true,
        });
        v.redraft();
        type_keys(&mut v, "<<");
        let preview = footer(&v);
        assert!(
            preview.contains("load 328→") && preview.contains("Sun Form -10→"),
            "{preview}"
        );
        type_keys(&mut v, "\n");
        assert!(footer(&v).contains("Form Sun -10 →"), "{}", footer(&v));
        let load = v.report.weeks[6].plan.show_load();
        type_keys(&mut v, "e");
        let w = v.writing.take().unwrap();
        let text = w
            .text
            .replace("70-76% Pace", "65% Pace")
            .replace("71-76% Pace", "60% Pace");
        v.written(w, Ok(Some(text)));
        let review = footer(&v);
        assert!(
            review.contains(&format!("load {load}→"))
                && review.contains(" easy ")
                && review.contains(" hard "),
            "{review}"
        );
        assert_eq!(v.report.weeks[6].plan.show_load(), load);
        type_keys(&mut v, "\x1bu");
        assert!(v.draft.changes.is_empty());
    }

    #[test]
    fn block_builds_from_one_week_deloads_and_undoes_in_one_step() {
        let mut r = Report::empty(NaiveDate::from_ymd_opt(2026, 12, 15).unwrap(), 4);
        r.zones.threshold = Some(3.125);
        r.events = crate::adjust::tests::big_week();
        let mut v = View::new(r.drafted(&Default::default()), Settings::default());
        v.go(28);
        let original = plans(&v);
        type_keys(&mut v, ":block\n");
        assert!(draw(&v).contains("Deload"));
        assert!(v.report.weeks[7].plan.load > v.report.weeks[8].plan.load);
        assert!(v.draft.changes.is_empty());
        type_keys(&mut v, "jjljjl\n");
        assert!(draw(&v).contains("Review block"));
        assert!(
            draw(&v).contains("4x8m") && draw(&v).contains("Easy 50m"),
            "{}",
            draw(&v)
        );
        type_keys(&mut v, "lll");
        let light = v.report.weeks[8].plan.load;
        assert!(light < v.report.weeks[7].plan.load);
        type_keys(&mut v, "\n");
        assert_eq!(v.draft.changes.len(), 28);
        assert_eq!(v.report.weeks[8].plan.load, light);
        let hard = v.planned(v.report.calendar[36].plans[0].key).unwrap();
        assert!(hard.description.contains("4x\n- 8m 95-97% Pace"));
        type_keys(&mut v, "u");
        assert_eq!(plans(&v), original);
        type_keys(&mut v, "B\x1b");
        assert_eq!(plans(&v), original);
    }

    #[test]
    fn block_excludes_occupied_weeks_until_marked_and_respects_the_loaded_window() {
        let mut v = big_week();
        type_keys(&mut v, "yjp");
        v.go(42);
        let before = plans(&v);
        type_keys(&mut v, "B");
        let text = draw(&v);
        assert!(
            text.contains("+existing") && text.contains("Build 1") && !text.contains("Build 2"),
            "{text}"
        );
        type_keys(&mut v, "\n");
        assert!(!draw(&v).contains("+existing"));
        type_keys(&mut v, "\x1b\x1bB");
        assert_eq!(v.report.weeks[7].plan.count, 7);
        assert_eq!(v.report.weeks[8].plan.count, 7);
        type_keys(&mut v, "jjjjjj ");
        assert_eq!(v.report.weeks[7].plan.count, 14);
        type_keys(&mut v, "\n\x1b\x1b");
        assert_eq!(plans(&v), before);
        v.go(56);
        type_keys(&mut v, "B");
        assert!(footer(&v).contains("No future week"));
    }

    #[test]
    fn scaling_a_week_previews_applies_and_repeats() {
        let mut view = big_week();
        let load = |view: &View, week: usize| view.report.weeks[week].plan.load;
        assert_eq!(load(&view, 6), 328.0);
        type_keys(&mut view, "V<<<");
        assert_eq!(load(&view, 6), 236.0, "previewed behind the sheet");
        assert!(view.draft.changes.is_empty());
        type_keys(&mut view, "jj ");
        assert_eq!(load(&view, 6), 250.0, "one left out");
        type_keys(&mut view, " js");
        let name =
            |view: &View, day: usize| view.report.calendar[day].plans[0].session.name.clone();
        let names = [name(&view, 45), name(&view, 47)];
        assert_eq!(names, ["Sub-T 4x4m", "Sub-T 6x3m"], "shorter reps for one");
        type_keys(&mut view, "S");
        let names = [name(&view, 45), name(&view, 47)];
        assert_eq!(names, ["Sub-T 4x4m", "Sub-T 8x2m"], "then for all");
        type_keys(&mut view, "\x1b");
        assert_eq!(load(&view, 6), 328.0);
        type_keys(&mut view, "<<<\n");
        assert_eq!(load(&view, 6), 236.0);
        assert!(
            footer(&view).contains("7 workouts to 70%"),
            "{}",
            footer(&view)
        );
        type_keys(&mut view, "u");
        assert!(view.draft.changes.is_empty(), "one undo step");
        type_keys(&mut view, "yjp");
        assert_eq!(load(&view, 7), 328.0);
        type_keys(&mut view, ".");
        assert_eq!(load(&view, 7), 656.0, "repeats the paste");
        type_keys(&mut view, "u<<<\nk.");
        assert_eq!((load(&view, 6), load(&view, 7)), (236.0, 236.0));
    }

    #[test]
    fn progress_swap_copy_and_rename_run_from_the_palette() {
        let mut view = big_week();
        let names = |view: &View, week: usize| -> Vec<String> {
            let days = 7 * week..7 * week + 7;
            let plans = plans(view).into_iter();
            plans
                .filter(|(d, _)| days.contains(d))
                .map(|p| p.1)
                .collect()
        };
        type_keys(&mut view, ":progress\njj-\n");
        let up = [
            "Recovery 20m",
            "Sub-T 3x9m",
            "Easy 45m",
            "Sub-T 4x7m",
            "Easy 50m",
            "Sub-T 9x3m",
            "Easy 75m",
        ];
        assert_eq!(names(&view, 6), up);
        type_keys(&mut view, "u:copy\nj\n");
        assert_eq!(names(&view, 8), names(&view, 6));
        assert!(footer(&view).contains("Copied 7 workouts to the week of 12-28"));
        type_keys(&mut view, "u:swap\nkkk");
        assert_eq!(names(&view, 4).len(), 7, "previewed on the other week");
        type_keys(&mut view, "\n");
        assert_eq!((names(&view, 4).len(), names(&view, 6).len()), (7, 0));
        view.go(28);
        type_keys(&mut view, ":swap\nj\n");
        assert!(
            view.draft.changes.is_empty(),
            "swapped back: nothing changed"
        );
        (view.focus, view.day) = (DAYS, 43);
        type_keys(&mut view, ":rename\n!\n");
        assert_eq!(names(&view, 6)[1], "Sub-T 3x8m!");
        type_keys(&mut view, ":nonsense\n");
        assert!(footer(&view).contains("Not a command: nonsense"));
    }

    #[test]
    fn a_new_workout_is_built_in_the_step_editor_and_previewed_behind_it() {
        let mut view = drafting();
        view.go(35);
        type_keys(&mut view, "o\n");
        assert_eq!(plans(&view).last().unwrap(), &(35, "Easy 30m".into()));
        assert!(view.draft.changes.is_empty(), "only a preview so far");
        type_keys(&mut view, "\x1b");
        assert_eq!(plans(&view).len(), 3);
        type_keys(&mut view, "o\n+++++");
        assert_eq!(view.report.weeks[5].plan.hours, 35.0 / 60.0);
        type_keys(&mut view, "E");
        let writing = view.writing.take().unwrap();
        let text = writing.text.replace("35m 70", "35mm 70");
        view.written(writing, Ok(Some(text)));
        assert!(footer(&view).contains("isn't a duration"));
        type_keys(&mut view, "\x1bE");
        let writing = view.writing.take().unwrap();
        assert!(writing.text.contains("- 35m"), "Esc goes back to the steps");
        let text = writing.text.replace("35m", "40m");
        view.written(writing, Ok(Some(text)));
        type_keys(&mut view, "\n");
        let plan = &view.report.calendar[35].plans[0];
        assert_eq!(plan.session.name, "Easy 40m");
        assert_eq!(plan.session.secs, 2_400.0);
        assert_eq!(plan.mark, crate::draft::Mark::New);
        assert_eq!(view.draft.changes.len(), 1);

        type_keys(&mut view, "s+++++");
        assert_eq!(view.report.calendar[35].plans[0].session.secs, 2_700.0);
        type_keys(&mut view, "\x1b");
        assert_eq!(view.report.calendar[35].plans[0].session.secs, 2_400.0);
        type_keys(&mut view, "u");
        assert!(view.draft.changes.is_empty());
        view.go(33);
        type_keys(&mut view, "s");
        assert!(footer(&view).contains("No steps here"));
    }

    #[test]
    fn a_template_is_previewed_and_added_next_to_what_is_there() {
        let mut view = drafting();
        view.go(33);
        type_keys(&mut view, "o");
        let shown = |view: &View| draw(view);
        assert!(shown(&view).contains("Loading your library"));
        view.shelve(Ok(crate::library::tests::library()));
        let list = shown(&view);
        for text in [
            "Easy 45m", "Singles", "Hills", "power", "Long", "Sherman", "Empty",
        ] {
            assert!(list.contains(text), "{text} in {list}");
        }
        let names = |view: &View| -> Vec<String> {
            let day = &view.report.calendar[33];
            day.plans.iter().map(|p| p.session.name.clone()).collect()
        };
        assert_eq!(names(&view), ["Sub-T 4x6m", "Easy 45m"], "previewed");
        type_keys(&mut view, "sherlong");
        assert_eq!(names(&view), ["Sub-T 4x6m"], "nothing by that name");
        type_keys(&mut view, "\x1b");
        assert_eq!(names(&view), ["Sub-T 4x6m"]);
        assert!(view.draft.changes.is_empty());
        type_keys(&mut view, "olong\n");
        assert_eq!(names(&view), ["Sub-T 4x6m", "Long"]);
        assert_eq!(view.draft.changes.len(), 1);
        let pair = view.report.calendar[33].pairs()[view.pair].1;
        assert_eq!(pair, Some(1), "the cursor is on it");
        type_keys(&mut view, "u");
        assert!(view.draft.changes.is_empty());
        type_keys(&mut view, "oempty\n++\n");
        assert_eq!(names(&view), ["Sub-T 4x6m", "Easy 32m"]);
    }

    #[test]
    fn picker_filters_and_keeps_copies_independent() {
        let mut v = drafting();
        v.shelve(Ok(crate::library::tests::library()));
        type_keys(&mut v, "oeasy*");
        assert!(draw(&v).contains("★"));
        v.press(key(KeyCode::Tab));
        v.press(key(KeyCode::Tab));
        assert!(draw(&v).contains("Favourites") && draw(&v).contains("Easy 45m"));
        type_keys(&mut v, "\no");
        v.press(key(KeyCode::Tab));
        assert!(draw(&v).contains("Recent") && draw(&v).contains("Easy 45m"));
        v.press(key(KeyCode::BackTab));
        let filter = KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL);
        v.press(filter);
        assert!(!draw(&v).contains("Hills"));
        v.press(filter);
        assert!(draw(&v).contains("Hills") && !draw(&v).contains("Easy 45m"));
        v.press(filter);
        v.press(key(KeyCode::BackTab));
        assert!(draw(&v).contains("Calendar") && draw(&v).contains("Easy 50m"));
    }
    #[test]
    fn saving_asks_for_a_name_a_folder_and_whether_to_replace() {
        use crate::library::Place;
        let mut view = drafting();
        view.shelve(Ok(crate::library::tests::library()));
        let place = |view: &mut View| match view.job.take() {
            Some(Job::Save(saving)) => Some((saving.event.name, saving.place)),
            _ => None,
        };
        // One that has been run can be saved too.
        type_keys(&mut view, "S 2\nj\n");
        assert_eq!(
            place(&mut view),
            Some(("Easy 50m 2".into(), Place::Folder(8)))
        );
        type_keys(&mut view, "\x1b");
        assert!(matches!(view.mode, Mode::Save(_)), "waits for the answer");
        view.saved(Err("Couldn't reach Intervals.icu".into()));
        assert!(draw(&view).contains("Couldn't reach"));
        type_keys(&mut view, "\n");
        assert!(place(&mut view).is_some(), "tried again");
        view.saved(Ok(()));
        assert!(footer(&view).contains("Saved Easy 50m 2 to Workouts"));

        let rename = |view: &mut View, name: &str| {
            type_keys(view, "S");
            (0..10).for_each(|_| view.press(key(KeyCode::Backspace)).then_some(()).unwrap());
            type_keys(view, name);
        };
        rename(&mut view, "Hills\n\n");
        assert_eq!(
            place(&mut view),
            None,
            "starts on the last folder, and asks"
        );
        assert!(draw(&view).contains("Workouts already has Hills"));
        for code in ['r', 'k'] {
            view.press(KeyEvent::new(KeyCode::Char(code), KeyModifiers::CONTROL));
            assert_eq!(place(&mut view), None);
            assert!(draw(&view).contains("Workouts already has Hills"));
        }
        type_keys(&mut view, "k");
        assert_eq!(place(&mut view).unwrap().1, Place::Folder(8));
        view.saved(Ok(()));
        rename(&mut view, "Hills\n\nr");
        assert_eq!(place(&mut view).unwrap().1, Place::Over(2));
        view.saved(Ok(()));
        type_keys(&mut view, "S\nj\nMine\n");
        assert_eq!(place(&mut view).unwrap().1, Place::NewFolder("Mine".into()));
        view.saved(Ok(()));
        assert!(footer(&view).contains("to Mine"));
        type_keys(&mut view, "S\nk\nSingles\n");
        assert_eq!(
            place(&mut view).unwrap().1,
            Place::Folder(7),
            "a folder that exists is not made again"
        );
        assert!(view.draft.changes.is_empty(), "the calendar is left alone");
    }

    #[test]
    fn text_from_the_editor_updates_the_plan_or_says_what_is_wrong() {
        let mut view = drafting();
        view.go(33);
        view.press(char_key('e'));
        let writing = view.writing.take().unwrap();
        assert_eq!(writing.text, "name: Sub-T 4x6m\ndate: 2026-12-05\n\n\n");
        let text = "name: Sub-T 4x6m\ndate: 2026-12-05\n\n4x\n- 6mm 95% Pace\n- 1m 60% Pace\n";
        view.written(writing, Ok(Some(text.into())));
        assert!(
            footer(&view).contains("Line 5: \"6mm\" isn't a duration"),
            "{}",
            footer(&view)
        );
        type_keys(&mut view, "e");
        let writing = view.writing.take().unwrap();
        assert_eq!(writing.text, text, "what was typed is not lost");
        let text = text.replace("6mm", "6m").replace("12-05", "12-07");
        view.written(writing, Ok(Some(text)));
        assert!(view.draft.changes.is_empty());
        let review = draw(&view);
        assert!(
            review.contains("Before · Sat 05 Dec") && review.contains("After · Mon 07 Dec"),
            "{review}"
        );
        type_keys(&mut view, "\n");
        assert_eq!(view.day, 35, "the cursor follows a new date");
        let plan = &view.report.calendar[35].plans[0];
        assert_eq!(
            (plan.session.secs, plan.session.load),
            (1_680.0, Some(38.0))
        );
        assert_eq!(plan.mark, crate::draft::Mark::Changed);

        type_keys(&mut view, "E");
        let writing = view.writing.take().unwrap();
        let power = writing.text.replace("95% Pace", "95%");
        view.written(writing, Ok(Some(power)));
        type_keys(&mut view, "\n");
        assert_eq!(view.report.weeks[5].plan.show_load(), "0+");
        let mut terminal = Terminal::new(TestBackend::new(120, 60)).unwrap();
        terminal
            .draw(|f| view.draw(f, &HashMap::new(), true))
            .unwrap();
        assert!(screen(&terminal).contains("L?"));
        type_keys(&mut view, "E");
        let writing = view.writing.take().unwrap();
        let far = writing.text.replace("2026", "2031");
        view.written(writing, Ok(Some(far)));
        assert!(footer(&view).contains("Past the loaded weeks"));
        type_keys(&mut view, "\x1buu");
        assert!(view.draft.changes.is_empty());
        view.go(32);
        type_keys(&mut view, "E");
        assert!(view.writing.is_none() && footer(&view).contains("locked"));
    }

    #[test]
    fn footer_shows_all_its_keys_at_any_width() {
        let report = report();
        for width in [40, 80, 120, 160, 200] {
            for focus in 0..PANEL_NAMES.len() {
                let mut view = View::new(report.clone(), Settings::default());
                view.focus = focus;
                let mut terminal = Terminal::new(TestBackend::new(width, 30)).unwrap();
                terminal
                    .draw(|f| view.draw(f, &HashMap::new(), false))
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
    fn shifted_movement_follows_the_rendered_columns_and_wraps() {
        let mut v = View::new(report(), Settings::default());
        let today = v.day;
        let render = |v: &mut View, width| {
            let mut t = Terminal::new(TestBackend::new(width, 24)).unwrap();
            t.draw(|f| v.draw(f, &HashMap::new(), true)).unwrap();
            screen(&t)
        };
        render(&mut v, 150);
        for (c, focus) in [
            ('J', DAYS),
            ('K', 0),
            ('L', 2),
            ('K', 5),
            ('J', 2),
            ('H', 0),
        ] {
            v.press(char_key(c));
            let screen = render(&mut v, 150);
            assert_eq!(v.focus, focus, "{c}: {screen}");
            if focus == 0 || focus == 2 {
                assert!(screen.starts_with(" INTERVALS.ICU"), "{screen}");
            } else {
                assert!(
                    screen.lines().last().unwrap().contains(PANEL_NAMES[focus]),
                    "{screen}"
                );
            }
            assert_eq!(v.day, today);
        }
        v.press(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::SHIFT));
        assert_eq!(v.focus, DAYS);
        v.press(key(KeyCode::Tab));
        assert_eq!(v.focus, 2);
        v.press(key(KeyCode::BackTab));
        assert_eq!(v.focus, DAYS);
        render(&mut v, 80);
        type_keys(&mut v, "J");
        assert_eq!(v.focus, 2);
        type_keys(&mut v, "HKH");
        assert_eq!(v.focus, 5);
        type_keys(&mut v, "L");
        assert_eq!((v.focus, v.day), (0, today));
    }

    #[test]
    fn keys_move_spatially_and_wrap() {
        let report = report();
        let mut view = View::new(report.clone(), Settings::default());
        let today = report.today_index.unwrap();
        let press = |view: &mut View, keys: &str| {
            for c in keys.chars() {
                view.press(char_key(c));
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

        view.press(key(KeyCode::Enter));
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

        view.press(key(KeyCode::Tab));
        press(&mut view, "h");
        assert_eq!((view.focus, view.day), (2, 21), "bar charts step weeks");
        view.press(key(KeyCode::Tab));
        view.press(key(KeyCode::Tab));
        press(&mut view, "l");
        assert_eq!((view.focus, view.day), (4, 22), "line charts step days");
        press(&mut view, "]");
        assert_eq!(view.day, today);

        view.press(key(KeyCode::Enter));
        let day = view.day;
        press(&mut view, "l");
        assert_eq!(view.day, day + 1);
        press(&mut view, "J");
        assert_eq!(view.focus, 5);
        press(&mut view, "K");
        assert_eq!(view.focus, 4);
        press(&mut view, "]]]]]]]]]]");
        assert_eq!((view.day / 7, view.zoom.as_ref().unwrap().start), (8, 4));
        view.press(key(KeyCode::Tab));
        view.press(key(KeyCode::Tab));
        assert_eq!(view.focus, 2, "zoom skips the days panel");
        assert!(view.press(char_key('q')));
        assert!(view.zoom.is_none());
        assert!(view.press(char_key('q')));
        assert!(!view.press(char_key('q')));
    }

    #[test]
    fn visual_mode_and_help_leave_selection_intact() {
        let mut v = big_week();
        type_keys(&mut v, "\nvll?undo");
        assert!(v.help.is_some());
        let mut t = Terminal::new(TestBackend::new(80, 24)).unwrap();
        t.draw(|f| v.draw(f, &HashMap::new(), true)).unwrap();
        assert!(screen(&t).contains("Ctrl-R"));
        type_keys(&mut v, "\x1b");
        assert!(v.help.is_none());
        assert_eq!(v.span(), (42, 44));
    }
    #[test]
    fn review_expands_steps_and_folds_weeks() {
        let mut v = big_week();
        type_keys(&mut v, "\nls+\nW ");
        assert!(draw(&v).contains("Before") && draw(&v).contains("Draft"));
        type_keys(&mut v, "z");
        assert!(!draw(&v).contains("Before"));
        type_keys(&mut v, "z");
        assert!(draw(&v).contains("Before"));
    }
    #[test]
    fn selected_card_stays_on_screen() {
        let mut v = big_week();
        v.settings.cards = true;
        let mut t = Terminal::new(TestBackend::new(80, 24)).unwrap();
        type_keys(&mut v, "\n");
        for _ in 0..7 {
            t.draw(|f| v.draw(f, &HashMap::new(), false)).unwrap();
            let plan = &v.report.calendar[v.day].plans[0];
            assert!(screen(&t).contains(&plan.session.name), "{}", screen(&t));
            type_keys(&mut v, "l");
        }
    }
    #[test]
    fn control_scroll_moves_half_a_page_and_survives_redraw() {
        let report = report();
        let mut view = View::new(report.clone(), Settings::default());
        let mut terminal = Terminal::new(TestBackend::new(140, 25)).unwrap();
        let streams = HashMap::new();
        let mut draw = |view: &mut View| {
            terminal.draw(|f| view.draw(f, &streams, false)).unwrap();
        };
        draw(&mut view);
        let down = KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL);
        let up = KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL);
        view.press(down);
        draw(&mut view);
        assert_eq!(view.dashboard_top, view.height / 2);
        assert_eq!((view.day, view.focus), (report.today_index.unwrap(), 0));
        view.press(up);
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
            terminal.draw(|f| view.draw(f, &streams, false)).unwrap();
        };
        let down = KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL);
        for (to, focus) in [(key(KeyCode::BackTab), 0), (key(KeyCode::Tab), 2)] {
            let mut view = View::new(report.clone(), Settings::default());
            view.press(key(KeyCode::Tab));
            for _ in 0..3 {
                view.press(down);
            }
            draw(&mut view);
            assert!(view.dashboard_top > 1);
            view.press(to);
            draw(&mut view);
            assert_eq!((view.focus, view.dashboard_top), (focus, 0));
        }
    }

    fn screen(terminal: &Terminal<TestBackend>) -> String {
        ui::text(terminal.backend().buffer(), false)
    }

    #[test]
    fn lap_navigation_wraps_and_cursor_motion_reveals_charts() {
        let mut v = View::new(crate::detail::tests::report(), Settings::default());
        let mut t = Terminal::new(TestBackend::new(80, 16)).unwrap();
        let data = HashMap::from([(
            "i217772515".into(),
            Load::Ready(crate::detail::tests::streams()),
        )]);
        let mut draw = |v: &mut View| {
            t.draw(|f| v.draw(f, &data, true)).unwrap();
            screen(&t)
        };
        type_keys(&mut v, "\n\n");
        draw(&mut v);
        type_keys(&mut v, "ik");
        let text = draw(&mut v);
        assert!(text.contains("▶10"), "{text}");
        type_keys(&mut v, "j");
        assert!(draw(&mut v).contains("▶1 "));
        type_keys(&mut v, "l");
        assert!(draw(&mut v).contains("Pace ·"));
        assert_eq!(v.detail.as_ref().unwrap().top, 0);
        type_keys(&mut v, "k");
        let mut fresh = v.base.clone();
        fresh.calendar[3].runs[0].laps.truncate(1);
        v.replace(fresh.clone());
        assert_eq!(v.detail.as_ref().unwrap().cursor.lap, None);
        draw(&mut v);
        fresh.calendar[3].runs[0].session.id = "different".into();
        v.replace(fresh);
        assert!(v.detail.is_none());
    }
    #[test]
    fn manual_laps_preview_cancel_save_and_reset() {
        let report = crate::detail::tests::report();
        let mut v = View::new(report.clone(), Settings::default());
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let data = HashMap::from([(
            "i217772515".into(),
            Load::Ready(crate::detail::tests::streams()),
        )]);
        let mut draw = |v: &mut View| {
            terminal.draw(|f| v.draw(f, &data, true)).unwrap();
            screen(&terminal)
        };
        type_keys(&mut v, "\n\n");
        draw(&mut v);
        type_keys(&mut v, "mjl");
        let text = draw(&mut v);
        assert!(text.contains("▶2") && text.contains("manual"), "{text}");
        assert_eq!(
            v.detail.as_ref().unwrap().frame.assignments,
            [Some(2), Some(5), Some(6), Some(8)]
        );
        type_keys(&mut v, "\x1b");
        assert!(!draw(&mut v).contains("manual"));
        type_keys(&mut v, "m jd\n");
        assert!(draw(&mut v).contains("skipped manually"));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("prefs.json");
        v.local.save(&path).unwrap();
        let mut v = View::new(report.clone(), Settings::default());
        v.local = crate::local::Local::load(&path).unwrap();
        type_keys(&mut v, "\n\n");
        draw(&mut v);
        type_keys(&mut v, "i");
        let text = draw(&mut v);
        assert!(
            text.contains("manual") && text.contains("skipped manually"),
            "{text}"
        );
        type_keys(&mut v, "maj a\n");
        assert!(v.detail.as_ref().unwrap().cursor.pins.is_empty());
        v.local = crate::local::Local::load(&path).unwrap();
        let mut fresh = report;
        fresh.calendar[3].runs[0].laps[1].start += 1;
        v.replace(fresh);
        assert!(v.detail.as_ref().unwrap().cursor.pins.is_empty());
    }
    #[test]
    fn nested_zoom_restores_cursor_lap_and_range() {
        let report = crate::detail::tests::report();
        let mut v = View::new(report.clone(), Settings::default());
        let mut t = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let data = HashMap::from([(
            "i217772515".into(),
            Load::Ready(crate::detail::tests::streams()),
        )]);
        let mut draw = |v: &mut View| {
            t.draw(|f| v.draw(f, &data, true)).unwrap();
            screen(&t)
        };
        type_keys(&mut v, "\n\n");
        draw(&mut v);
        type_keys(&mut v, "jjzl L z");
        assert!(draw(&mut v).contains("ZOOM 2"));
        let selected = v.detail.as_ref().unwrap().cursor.range.unwrap();
        type_keys(&mut v, "z");
        assert_eq!(v.detail.as_ref().unwrap().cursor.levels.len(), 2);
        type_keys(&mut v, "0h\x1b");
        let text = draw(&mut v);
        assert!(
            text.contains("ZOOM 1") && text.contains("11:00") && text.contains("16:00"),
            "{text}"
        );
        let c = &v.detail.as_ref().unwrap().cursor;
        assert_eq!(c.at, selected.1);
        assert_eq!(c.range, Some(selected));
        type_keys(&mut v, "\x1b");
        let c = &v.detail.as_ref().unwrap().cursor;
        assert_eq!(
            (c.lap, c.range, c.zoom()),
            (Some(1), Some((660, 960)), None)
        );
        type_keys(&mut v, "zl L z");
        let mut fresh = report;
        fresh.calendar[3].runs[0].laps[1].end -= 1;
        v.replace(fresh);
        assert!(v.detail.as_ref().unwrap().cursor.levels.is_empty());
    }
    #[test]
    fn zoom_uses_original_time_and_stops_at_selection_edges() {
        let report = crate::detail::tests::report();
        let mut v = View::new(report, Settings::default());
        let mut t = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let streams = HashMap::from([(
            "i217772515".into(),
            Load::Ready(crate::detail::tests::streams()),
        )]);
        type_keys(&mut v, "\n\n");
        t.draw(|f| v.draw(f, &streams, true)).unwrap();
        type_keys(&mut v, "jjz0h");
        assert_eq!(v.detail.as_ref().unwrap().cursor.at, 660);
        type_keys(&mut v, "$l");
        assert_eq!(v.detail.as_ref().unwrap().cursor.at, 960);
        t.draw(|f| v.draw(f, &streams, true)).unwrap();
        let text = screen(&t);
        assert!(
            text.contains("ZOOM") && text.contains("11:00") && text.contains("16:00"),
            "{text}"
        );
        type_keys(&mut v, "\x1bi");
        t.draw(|f| v.draw(f, &streams, true)).unwrap();
        assert!(screen(&t).contains("matched work laps"));
        type_keys(&mut v, "i\x1b");
        assert!(v.detail.as_ref().unwrap().cursor.range.is_none());
    }
    #[test]
    fn days_panel_opens_a_day_and_measures_marked_ranges_and_laps() {
        let report = crate::detail::tests::report();
        let mut view = View::new(report.clone(), Settings::default());
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        let mut streams = HashMap::new();
        view.press(key(KeyCode::Tab));
        assert_eq!(view.focus, DAYS);
        view.press(char_key('k'));
        assert_eq!(view.day, 2);
        assert!(view.wanted().is_empty());
        view.press(char_key('j'));
        assert_eq!(view.wanted(), ["i217772515"]);

        terminal.draw(|f| view.draw(f, &streams, false)).unwrap();
        assert!(screen(&terminal).contains("│ run"));
        view.press(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL));
        terminal.draw(|f| view.draw(f, &streams, false)).unwrap();
        assert!(view.settings.cards && screen(&terminal).contains("✓ 115%"));

        view.press(key(KeyCode::Enter));
        terminal.draw(|f| view.draw(f, &streams, false)).unwrap();
        assert!(screen(&terminal).contains("Loading streams"));
        streams.insert(
            "i217772515".to_string(),
            Load::Ready(crate::detail::tests::streams()),
        );
        terminal.draw(|f| view.draw(f, &streams, false)).unwrap();
        let column = 2700 / 111;
        view.press(char_key('l'));
        view.press(char_key(' '));
        view.press(char_key('L'));
        terminal.draw(|f| view.draw(f, &streams, false)).unwrap();
        assert!(screen(&terminal).contains("Range · measuring"));
        view.press(char_key(' '));
        let cursor = &view.detail.as_ref().unwrap().cursor;
        assert_eq!(
            (cursor.mark, cursor.range),
            (None, Some((column, 11 * column)))
        );
        terminal.draw(|f| view.draw(f, &streams, false)).unwrap();
        assert!(
            screen(&terminal).contains("0:24 → 4:24"),
            "{}",
            screen(&terminal)
        );

        view.press(char_key('j'));
        view.press(char_key('j'));
        let cursor = &view.detail.as_ref().unwrap().cursor;
        assert_eq!(
            (cursor.lap, cursor.range, cursor.at),
            (Some(1), Some((660, 960)), 660)
        );
        view.press(key(KeyCode::Esc));
        assert!(view.detail.as_ref().unwrap().cursor.span().is_none());
        view.press(key(KeyCode::Esc));
        assert!(view.detail.is_none());
        view.press(key(KeyCode::Enter));
        assert!(view.press(char_key('q')) && view.detail.is_none());
        assert!(view.press(char_key('q')));
        assert!(!view.press(char_key('q')));
    }
    #[test]
    fn transposed_write_quit_cannot_discard_the_draft() {
        let mut v = drafting();
        type_keys(&mut v, "jd:qw");

        assert!(
            v.press(key(KeyCode::Enter)),
            "qw discarded pending deletion and exited"
        );
    }
    #[test]
    fn cannot_force_delete_a_newly_paired_workout() {
        let mut v = drafting();
        type_keys(&mut v, "jdW");
        v.job.take();
        let mut theirs = v.base.events[1].clone();
        theirs.paired = true;
        v.checked(Ok([(theirs.key, Some(theirs))].into()));
        type_keys(&mut v, "o\n");
        assert!(
            !matches!(v.job, Some(Job::Send(_))),
            "queued deletion of newly paired workout"
        );
    }
    #[test]
    fn cancelled_write_cannot_authorize_new_deletions() {
        let mut v = drafting();
        type_keys(&mut v, "jd:w\n");
        let first = v.job.take();
        let Some(Job::Check(id, _)) = first else {
            panic!()
        };
        v.press(key(KeyCode::Esc));
        v.go(33);
        type_keys(&mut v, "d:w\n");
        assert!(matches!(v.job.take(), Some(Job::Check(..))));
        v.checked_for(id, Ok(Conflicts::new()));
        v.press(key(KeyCode::Enter));
        if let Some(Job::Send(c)) = v.job {
            panic!("first reply authorized {} deletions", c.len())
        }
    }
    #[test]
    fn write_quit_waits_for_every_confirmation() {
        let mut v = drafting();
        type_keys(&mut v, "yp:wq\n");
        v.checked(Ok(Conflicts::new()));
        v.press(key(KeyCode::Enter));
        assert!(v.sent(sent(&v, None, 0)), "quit despite missing result");
    }
    #[test]
    fn refresh_tracks_selected_plan_after_reordering() {
        let mut v = drafting();
        type_keys(&mut v, "j");
        let desired = v.targets().0;
        let mut fresh = v.base.clone();
        fresh
            .events
            .insert(0, crate::draft::tests::event(0, 4, "Extra"));
        v.replace(fresh);
        assert_eq!(v.targets().0, desired);
    }
    #[test]
    fn step_editor_local_undo_redo() {
        let mut v = big_week();
        type_keys(&mut v, "\nls+");
        let old = draw(&v);
        type_keys(&mut v, "d");
        let deleted = draw(&v);
        assert_ne!(old, deleted);
        type_keys(&mut v, "u");
        assert_eq!(draw(&v), old);
        v.press(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));
        assert_eq!(draw(&v), deleted);
    }
}
