//! Run templates in library folders. Calendar and plan entries stay separate.
use super::*;
use crate::{
    planner::Writing,
    ui::{self, ACCENT, EASY, HARD},
};
use std::collections::BTreeSet;

#[derive(Clone)]
pub struct Item {
    pub folder: i64,
    pub name: String,
    pub event: PlanEvent,
}
pub enum Change {
    Remove(Vec<Item>),
    Update(Box<(Item, PlanEvent)>),
}
pub struct Paste {
    pub folder: i64,
    pub name: String,
    pub events: Vec<PlanEvent>,
}

impl Paste {
    fn new(folder: &Folder, source: &[PlanEvent]) -> Self {
        let mut names: BTreeSet<_> = folder.workouts.iter().map(|e| e.name.clone()).collect();
        let events = source
            .iter()
            .map(|e| {
                let mut event = copy(e, PlanKey::New(Uuid::new_v4()));
                let mut n = 1;
                while !names.insert(event.name.clone()) {
                    event.name = if n == 1 {
                        format!("{} (copy)", e.name)
                    } else {
                        format!("{} (copy {n})", e.name)
                    };
                    n += 1;
                }
                event
            })
            .collect();
        Self {
            folder: folder.id,
            name: folder.name.clone(),
            events,
        }
    }
}

#[derive(Default)]
enum State {
    #[default]
    List,
    Search,
    Rename(Box<Item>, Input),
    Paste(Paste, usize),
    Text(Option<Box<Item>>, Option<String>),
    Confirm(Change, usize),
    Sending,
}
#[derive(Default)]
pub struct Manager {
    query: Input,
    target: usize,
    at: usize,
    marks: BTreeSet<PlanKey>,
    focus_after_save: Option<(i64, String)>,
    state: State,
    notice: Option<String>,
}

impl Manager {
    pub fn listing(&self) -> bool {
        matches!(self.state, State::List)
    }

    fn visible(&self, view: &View) -> Vec<Item> {
        let all: Vec<_> = view
            .folders()
            .into_iter()
            .flat_map(|f| {
                f.workouts
                    .iter()
                    .filter(|e| {
                        matches!(e.key,PlanKey::Sent(id) if id>0) && accepts(e, self.target)
                    })
                    .map(|e| Item {
                        folder: f.id,
                        name: f.name.clone(),
                        event: e.clone(),
                    })
            })
            .collect();
        palette::find(
            self.query.value(),
            all.iter().map(|e| format!("{} {}", e.event.name, e.name)),
        )
        .into_iter()
        .map(|i| all[i].clone())
        .collect()
    }
    pub fn footer(&self) -> Line<'static> {
        let text = match &self.state {
            State::List => format!(
                "{PICK_J}/{PICK_K} move · {LIB_SEARCH} search · {LIB_MARK} mark · {LIB_ALL} all · {REFRESH} reload · {HELP} help"
            ),
            State::Paste(..) => "Creates new templates. Originals stay in place.".into(),
            State::Search => format!("{OPEN} finish search · {BACK} clear"),
            State::Rename(..) => format!("{OPEN} review · {BACK} cancel"),
            State::Text(..) => format!("{LIB_EDIT} fix text · {BACK} cancel"),
            State::Confirm(Change::Remove(_), _) => {
                "Deletion is permanent. Calendar workouts stay in place.".into()
            }
            State::Confirm(..) => "Save this change directly to the library?".into(),
            State::Sending => "Updating library…".into(),
        };
        Line::from(vec![
            ui::badge("LIBRARY", EASY),
            Span::raw(format!(" {text}")),
        ])
    }
    pub fn draw(&self, view: &View, buf: &mut Buffer, area: Rect) {
        if let State::Paste(paste, at) = &self.state {
            let rows = paste
                .events
                .iter()
                .map(|event| {
                    Row::new(Line::styled(format!("+ {}", event.name), EASY))
                        .right(clock(event.metrics.secs))
                })
                .collect::<Vec<_>>();
            let title = format!(
                "Paste {} into {}",
                count(rows.len(), "template"),
                paste.name
            );
            let keys = format!(
                "{LEFT}/{RIGHT} folder · {ROW_DOWN}/{ROW_UP} inspect · {OPEN} paste · {BACK} cancel"
            );
            sheet::draw(buf, area, (&title, &keys), &rows, *at, true);
            return;
        }
        if let State::Confirm(change, at) = &self.state {
            match change {
                Change::Remove(items) => {
                    let rows: Vec<_> = items
                        .iter()
                        .map(|i| {
                            Row::new(Line::styled(format!("− {}", i.event.name), HARD))
                                .right(i.name.clone())
                        })
                        .collect();
                    sheet::draw(
                        buf,
                        area,
                        (
                            &format!("Delete {} library templates?", items.len()),
                            &format!(
                                "{ROW_DOWN}/{ROW_UP} inspect · {LIB_CONFIRM} delete permanently · {BACK} cancel"
                            ),
                        ),
                        &rows,
                        *at,
                        true,
                    );
                }
                Change::Update(pair) => {
                    let mut rows = vec![];
                    for (label, e, col) in [
                        ("Before", &pair.0.event, ui::PLAN),
                        ("After", &pair.1, EASY),
                    ] {
                        rows.push(
                            Row::new(Line::styled(format!("{label} · {}", e.name), col))
                                .right(clock(e.metrics.secs)),
                        );
                        rows.extend(e.description.lines().map(|l| Row::new(format!("  {l}"))));
                    }
                    sheet::draw(
                        buf,
                        area,
                        (
                            "Update library template",
                            &format!("{ROW_DOWN}/{ROW_UP} inspect · {OPEN} save · {BACK} cancel"),
                        ),
                        &rows,
                        (*at).min(rows.len() - 1),
                        true,
                    );
                }
            }
            return;
        }
        let items = self.visible(view);
        let title = format!(
            "Run library · {} shown · {} marked",
            items.len(),
            self.marks.len()
        );
        let keys = format!(
            "{LIB_ADD} new · {OPEN}/{LIB_EDIT} edit · {LIB_APPEND}/{LIB_CHANGE}/{LIB_INSERT} name · {LIB_YANK} yank · {LIB_PASTE} paste · {LIB_DELETE} delete"
        );
        let inner = sheet::frame(buf, area, (&title, &keys), 22);
        if inner.height < 5 {
            return;
        }
        let line = |i| Rect::new(inner.x + 1, inner.y + i, inner.width.saturating_sub(2), 1);
        filter_bar(buf, line(0), self.target);
        match &self.state {
            State::Rename(item, _) => {
                Paragraph::new(format!("Rename · {} / {}", item.name, item.event.name))
                    .render(line(1), buf);
            }
            State::Search => crate::planner::draw_input(buf, line(1), &self.query),
            _ => Paragraph::new(format!("Search  {}", self.query.value())).render(line(1), buf),
        }
        let at = self.at.min(items.len().saturating_sub(1));
        let room = usize::from(inner.height.saturating_sub(7).max(1));
        let top = (at + 1).saturating_sub(room);
        for (i, item) in items.iter().enumerate().skip(top).take(room) {
            let mut r = line(3 + (i - top) as u16);
            let mark = if self.marks.contains(&item.event.key) {
                "✓"
            } else {
                " "
            };
            Paragraph::new(Line::styled(
                format!("{}{mark}", if i == at { "▶" } else { " " }),
                ACCENT,
            ))
            .render(r, buf);
            if i == at {
                buf.set_style(r, Style::new().bg(TINT).bold());
            }
            r.x += 3;
            r.width = r.width.saturating_sub(3);
            if i == at
                && let State::Rename(_, input) = &self.state
            {
                crate::planner::draw_input(buf, r, input);
            } else {
                draw_template(&item.name, &item.event, 30, buf, r);
            }
        }
        if inner.height >= 9
            && let Some(item) = items.get(at)
        {
            for (i, l) in item
                .event
                .description
                .lines()
                .filter(|l| !l.is_empty())
                .take(3)
                .enumerate()
            {
                Paragraph::new(Line::styled(l, MUTED))
                    .render(line(inner.height - 4 + i as u16), buf);
            }
        }
        let message = match &view.fetch {
            Refresh::Running | Refresh::Requested => "Loading library…",
            Refresh::Failed(e) => e,
            _ if items.is_empty() => "No matching run templates",
            _ => "",
        };
        Paragraph::new(Line::styled(
            if matches!(view.fetch, Refresh::Failed(_)) {
                message
            } else {
                self.notice
                    .as_deref()
                    .or(view.notice.as_deref())
                    .unwrap_or(message)
            },
            ORANGE,
        ))
        .render(line(inner.height - 1), buf);
    }
}

fn write(item: Option<&Item>, retry: Option<&str>) -> Writing {
    let e = item.map(|i| i.event.clone()).unwrap_or_else(|| PlanEvent {
        name: "New run".into(),
        sport: "Run".into(),
        description: crate::steps::STEADY.into(),
        ..Default::default()
    });
    let text = retry
        .map(str::to_owned)
        .unwrap_or_else(|| format!("name: {}\n\n{}\n", e.name, e.description));
    let mut w = Writing::new(e, None);
    w.text = text;
    w
}

impl View {
    pub(super) fn focus_saved_template(&mut self) {
        let Mode::Manage(m) = &self.mode else { return };
        let Some((folder, name)) = &m.focus_after_save else {
            return;
        };
        let at = m
            .visible(self)
            .iter()
            .position(|i| i.folder == *folder && i.event.name == *name);
        if let Mode::Manage(m) = &mut self.mode {
            if let Some(at) = at {
                m.at = at;
            }
            m.focus_after_save = None;
        }
    }

    pub fn manage(&mut self) {
        self.want_library();
        self.mode = Mode::Manage(Box::default());
    }

    pub fn template_written(&mut self, result: Result<Option<String>, String>) {
        let Mode::Manage(m) = &mut self.mode else {
            return;
        };
        let State::Text(old, retry) = &mut m.state else {
            return;
        };
        let text = match result {
            Ok(Some(text)) => text,
            Ok(None) => {
                if retry.is_none() {
                    m.state = State::List;
                }
                return;
            }
            Err(e) => {
                m.notice = Some(e);
                return;
            }
        };
        let base = old
            .as_ref()
            .map(|i| i.event.clone())
            .unwrap_or_else(|| PlanEvent {
                sport: "Run".into(),
                ..Default::default()
            });
        let event = match base.read_file(&text, &self.base.zones) {
            Ok(e)
                if !e.name.trim().is_empty()
                    && e.day() == base.day()
                    && !e.description.trim().is_empty() =>
            {
                e
            }
            res => {
                m.notice = Some(
                    res.err()
                        .unwrap_or_else(|| "Keep a name and at least one step".into()),
                );
                *retry = Some(text);
                return;
            }
        };
        m.notice = None;
        if let Some(item) = old.take() {
            m.state = State::Confirm(Change::Update(Box::new((*item, event))), 0);
        } else {
            m.state = State::List;
            let Mode::Manage(back) = std::mem::take(&mut self.mode) else {
                return;
            };
            self.mode = Mode::Save(Box::new(Save {
                back: Some(back),
                name: event.name.clone().into(),
                event,
                at: 0,
                folder: Input::default(),
                ask: Ask::Folder,
                problem: None,
            }));
        }
    }

    pub fn press_manager(&mut self, key: KeyEvent) {
        let Mode::Manage(m) = &self.mode else { return };
        let items = m.visible(self);
        let folders: Vec<_> = self.library.iter().flatten().filter(|f| !f.plan).collect();
        let Mode::Manage(m) = &mut self.mode else {
            return;
        };
        let code = crate::planner::letter(key.code);
        let n = items.len();
        m.at = m.at.min(n.saturating_sub(1));
        let picked = items.get(m.at);
        if matches!(m.state, State::Sending) {
            return;
        }
        if matches!(code, keys::BACK) || STOP.matches(key) {
            match m.state {
                State::List => self.mode = Mode::Normal,
                _ => {
                    if matches!(m.state, State::Search) {
                        m.query = Input::default();
                        m.at = 0;
                    }
                    m.notice = None;
                    m.state = State::List;
                }
            }
            return;
        }
        match &mut m.state {
            State::Search => {
                if OPEN.matches(key) {
                    m.state = State::List;
                } else {
                    type_into(&mut m.query, key);
                    m.at = 0;
                }
            }
            State::Rename(item, input) => {
                m.notice = None;
                if OPEN.matches(key) {
                    if input.value().trim().is_empty() {
                        m.notice = Some("Enter a template name".into());
                        return;
                    }
                    if input.value().trim() == item.event.name {
                        m.state = State::List;
                        return;
                    }
                    let new = PlanEvent {
                        name: input.value().trim().into(),
                        ..item.event.clone()
                    };
                    m.state = State::Confirm(Change::Update(Box::new(((**item).clone(), new))), 0);
                } else {
                    type_into(input, key);
                }
            }
            State::Paste(paste, at) => {
                let Some(index) = folders.iter().position(|f| f.id == paste.folder) else {
                    m.notice = Some("Folder missing. Reload the library.".into());
                    m.state = State::List;
                    return;
                };
                match code {
                    keys::LEFT | keys::RIGHT => {
                        let shift = if code == keys::LEFT {
                            folders.len() - 1
                        } else {
                            1
                        };
                        *paste = Paste::new(
                            folders[(index + shift) % folders.len()],
                            &self.collection.yanked,
                        );
                    }
                    keys::ROW_DOWN => *at = (*at + 1) % paste.events.len(),
                    keys::ROW_UP => *at = (*at + paste.events.len() - 1) % paste.events.len(),
                    _ if OPEN.matches(key) => {
                        m.focus_after_save = Some((paste.folder, paste.events[0].name.clone()));
                        let State::Paste(paste, _) =
                            std::mem::replace(&mut m.state, State::Sending)
                        else {
                            return;
                        };
                        self.job = Some(Job::PasteTemplates(paste));
                    }
                    _ => {}
                }
            }
            State::Text(item, retry) => {
                if LIB_EDIT.matches(key) || OPEN.matches(key) {
                    self.writing = Some(write(item.as_deref(), retry.as_deref()));
                }
            }
            State::Confirm(task, at) => {
                let (confirm, len) = match task {
                    Change::Remove(v) => (LIB_CONFIRM.matches(key), v.len()),
                    Change::Update(pair) => (
                        OPEN.matches(key),
                        pair.0.event.description.lines().count()
                            + pair.1.description.lines().count()
                            + 2,
                    ),
                };
                if confirm {
                    let State::Confirm(task, _) = std::mem::replace(&mut m.state, State::Sending)
                    else {
                        return;
                    };
                    self.job = Some(Job::Manage(task));
                } else if matches!(code, keys::ROW_DOWN | keys::ROW_UP) {
                    *at = if code == keys::ROW_DOWN {
                        (*at + 1).min(len - 1)
                    } else {
                        at.saturating_sub(1)
                    };
                }
            }
            State::List => {
                m.notice = None;
                if FILTER.matches(key) {
                    m.target = (m.target + 1) % 3;
                    m.at = 0;
                    m.marks.clear();
                    return;
                }
                if let Some(at) = palette::moved(key, Some(m.at), n) {
                    m.at = at;
                    return;
                }
                if key
                    .modifiers
                    .contains(ratatui::crossterm::event::KeyModifiers::CONTROL)
                {
                    return;
                }
                match code {
                    keys::CLOSE => self.mode = Mode::Normal,
                    keys::REFRESH => {
                        self.fetch = Refresh::Requested;
                        m.marks.clear();
                    }
                    keys::ROW_DOWN if n > 0 => m.at = (m.at + 1) % n,
                    keys::ROW_UP if n > 0 => m.at = (m.at + n - 1) % n,
                    keys::LIB_SEARCH => {
                        m.state = State::Search;
                        m.marks.clear();
                    }
                    _ if self.fetch != Refresh::Idle => {
                        m.notice = Some(format!("{REFRESH} reload library before editing"))
                    }
                    keys::LIB_ALL => {
                        if m.marks.len() == n {
                            m.marks.clear();
                        } else {
                            m.marks = items.iter().map(|i| i.event.key).collect();
                        }
                    }
                    keys::LIB_MARK => {
                        if let Some(item) = picked
                            && !m.marks.insert(item.event.key)
                        {
                            m.marks.remove(&item.event.key);
                        }
                    }
                    keys::LIB_PASTE => {
                        if self.collection.yanked.is_empty() {
                            m.notice =
                                Some(format!("Nothing yanked · {LIB_YANK} copies templates"));
                        } else if let Some(folder) = folders
                            .iter()
                            .find(|f| picked.is_some_and(|i| i.folder == f.id))
                            .or(folders.first())
                        {
                            m.state = State::Paste(Paste::new(folder, &self.collection.yanked), 0);
                        } else {
                            m.notice = Some("No library folders available".into());
                        }
                    }
                    keys::LIB_DELETE | keys::LIB_YANK if n > 0 => {
                        let selected = if m.marks.is_empty() {
                            vec![items[m.at].clone()]
                        } else {
                            items
                                .into_iter()
                                .filter(|i| m.marks.contains(&i.event.key))
                                .collect()
                        };
                        if selected.is_empty() {
                            return;
                        }
                        if code == keys::LIB_YANK {
                            m.notice = Some(format!(
                                "Yanked {} · {LIB_PASTE} paste",
                                count(selected.len(), "template")
                            ));
                            self.collection.yanked =
                                selected.into_iter().map(|i| i.event).collect();
                            m.marks.clear();
                        } else {
                            m.state = State::Confirm(Change::Remove(selected), 0);
                        }
                    }
                    keys::NAME | keys::LIB_APPEND | keys::LIB_INSERT | keys::LIB_CHANGE => {
                        if let Some(item) = picked {
                            let mut input: Input = if code == keys::LIB_CHANGE {
                                Input::default()
                            } else {
                                item.event.name.clone().into()
                            };
                            if code == keys::LIB_INSERT {
                                input.handle(tui_input::InputRequest::GoToStart);
                            }
                            m.state = State::Rename(Box::new(item.clone()), input);
                        }
                    }
                    keys::OPEN | keys::LIB_EDIT | keys::LIB_ADD => {
                        let item = if code == keys::LIB_ADD {
                            None
                        } else if let Some(item) = picked {
                            Some(Box::new(item.clone()))
                        } else {
                            return;
                        };
                        self.writing = Some(write(item.as_deref(), None));
                        m.state = State::Text(item, None);
                    }
                    _ => {}
                }
            }
            State::Sending => {}
        }
    }

    pub fn managed(&mut self, result: Result<String, String>) {
        self.fetch = Refresh::Requested;
        if let Mode::Manage(m) = &mut self.mode {
            m.state = State::List;
            m.marks.clear();
            if result.is_err() {
                m.focus_after_save = None;
            }
            m.notice = Some(result.unwrap_or_else(|e| e));
        }
    }
}
