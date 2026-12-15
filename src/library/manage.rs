//! Run templates in library folders. Calendar and plan entries stay separate.
use super::*;
use crate::edit::Review;
use crate::{
    planner::Writing,
    ui::{self, ACCENT, EASY, HARD},
};
use std::collections::BTreeSet;

#[derive(Clone, Serialize, Deserialize)]
pub struct Item {
    pub folder: i64,
    pub name: String,
    pub event: PlanEvent,
}
pub enum Change {
    Remove(Vec<Item>),
    Restore(Vec<Item>),
    Update(Vec<(Item, PlanEvent)>),
}
#[derive(Default)]
pub struct Paste {
    pub folder: i64,
    pub name: String,
    pub events: Vec<PlanEvent>,
}

impl Paste {
    pub(crate) fn new(folder: &Folder, source: &[PlanEvent]) -> Self {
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
    Review(Box<Review>),
    Create(Option<(String, usize)>),
    Delete(Vec<Item>, usize),
    History(history::Browser),
    Sending,
}
#[derive(Default)]
pub struct Manager {
    query: Input,
    target: usize,
    at: usize,
    marks: BTreeSet<PlanKey>,
    anchor: Option<usize>,
    preview: Preview,
    focus_after_save: Option<(i64, String)>,
    state: State,
    notice: Option<String>,
}

impl Manager {
    pub fn can_help(&self) -> bool {
        matches!(
            self.state,
            State::List | State::Review(_) | State::History(_)
        )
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
    fn clear_marks(&mut self) {
        self.anchor = None;
        self.marks.clear();
    }

    fn move_to(&mut self, at: usize, items: &[Item]) {
        self.at = at;
        self.preview.reset();
        if let Some(anchor) = self.anchor {
            self.marks = items
                .iter()
                .enumerate()
                .filter(|(i, _)| (anchor.min(at)..=anchor.max(at)).contains(i))
                .map(|(_, i)| i.event.key)
                .collect();
        }
    }

    pub fn footer(&self) -> Line<'static> {
        let text = match &self.state {
            State::List => format!(
                "{PICK_J}/{PICK_K} move  {LIB_RANGE}/{LIB_MARKS} mark  {LIB_ALL} all  {LIB_SEARCH} find  {LIB_HISTORY} history  {COMMAND} adjust {HELP}"
            ),
            State::Review(review) => review.footer(),
            State::Search => format!("{OPEN} finish search · {BACK} clear"),
            State::Rename(..) => format!("{OPEN} review · {BACK} cancel"),
            State::Create(..) => format!("{LIB_EDIT} fix text · {BACK} cancel"),
            State::Delete(..) => {
                format!("{LIB_HISTORY} history can restore copies · Calendar stays unchanged")
            }
            State::History(h) => h.footer(),
            State::Sending => "Updating library…".into(),
        };
        Line::from(vec![
            ui::badge("LIBRARY", EASY),
            Span::raw(format!(" {text}")),
        ])
    }
    pub fn draw(&self, view: &View, buf: &mut Buffer, area: Rect) {
        if let State::Review(review) = &self.state {
            return review.draw(buf, area);
        }
        if let State::History(h) = &self.state {
            return h.draw(&view.local.library, buf, area);
        }
        if let State::Delete(items, at) = &self.state {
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
            return;
        }
        let items = self.visible(view);
        let title = format!(
            "Run library · {} shown · {} marked{}",
            items.len(),
            self.marks.len(),
            if self.anchor.is_some() {
                " · RANGE"
            } else if !self.marks.is_empty() {
                " · Space toggle"
            } else {
                ""
            }
        );
        let keys = if self.marks.is_empty() {
            format!(
                "{LIB_ADD} new · {OPEN}/{LIB_EDIT} edit · {LIB_APPEND}/{LIB_CHANGE}/{LIB_INSERT} name · {LIB_YANK} yank · {LIB_PASTE} paste · {LIB_DELETE} delete"
            )
        } else {
            format!(
                "{OPEN}/{LIB_EDIT} edit marked · {LIB_YANK} yank · {LIB_DELETE} delete · {LIB_MARK} toggle · {BACK} clear"
            )
        };
        let inner = sheet::frame(buf, area, (&title, &keys), area.height.min(36));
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
        let available = Rect {
            height: inner.height - 3,
            ..line(2)
        };
        let (room, preview) = Preview::split(available, items.len());
        let top = (at + 1).saturating_sub(room);
        let widest = items
            .iter()
            .map(|item| Line::raw(&item.event.name).width())
            .max()
            .unwrap_or(0) as u16;
        for (i, item) in items.iter().enumerate().skip(top).take(room) {
            let mut r = line(2 + (i - top) as u16);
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
            if self.marks.contains(&item.event.key) {
                buf.set_style(r, Style::new().bg(TINT));
            }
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
                draw_template(&item.name, &item.event, widest, buf, r);
            }
        }
        if let Some(item) = items.get(at) {
            self.preview.workout(buf, preview, &item.event, "");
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

fn create(retry: Option<&(String, usize)>) -> Writing {
    let event = PlanEvent {
        name: "New run".into(),
        sport: "Run".into(),
        description: crate::steps::STEADY.into(),
        ..Default::default()
    };
    let (text, line) = retry.cloned().unwrap_or_else(|| (event.template_file(), 1));
    let mut w = Writing::new(event, None);
    w.text = text;
    w.line = line;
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
        if let State::Review(review) = &mut m.state {
            if review.written(result, &self.report) {
                m.state = State::List;
            }
            return;
        }
        let State::Create(retry) = &mut m.state else {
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
        let base = PlanEvent {
            sport: "Run".into(),
            ..Default::default()
        };
        let event = match base.read_file(&text, &self.base.zones) {
            Ok(e)
                if !e.name.trim().is_empty()
                    && e.day() == base.day()
                    && !e.description.trim().is_empty() =>
            {
                e
            }
            res => {
                let (line, message) = match res {
                    Err(e) => (e.line, e.to_string()),
                    Ok(e) => (
                        if e.name.trim().is_empty() { 1 } else { 3 },
                        "Keep a name and a description without a date".into(),
                    ),
                };
                m.notice = Some(message);
                *retry = Some((text, line));
                return;
            }
        };
        m.notice = None;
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
        if let State::Review(review) = &mut m.state
            && review.command_key(key, &self.base.zones)
        {
            return;
        }
        if let State::History(h) = &mut m.state {
            match h.press(
                key,
                &self.local.library,
                self.library.as_deref().unwrap_or_default(),
            ) {
                history::Action::Close => m.state = State::List,
                history::Action::Send(change) => {
                    m.state = State::Sending;
                    self.job = Some(Job::Manage(change));
                }
                history::Action::Stay => {}
            }
            return;
        }
        if matches!(code, keys::BACK) || STOP.matches(key) {
            match m.state {
                State::List if !m.marks.is_empty() => m.clear_marks(),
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
                    m.state = State::Review(Box::new(Review::rename((**item).clone(), new)));
                } else {
                    type_into(input, key);
                }
            }
            State::Review(review) => {
                if LIB_BULK.matches(key) || LIB_EDIT.matches(key) {
                    self.writing = Some(review.writing());
                } else if let Some(job) = review.library_job(key, &folders, &self.collection.yanked)
                {
                    if let Job::PasteTemplates(paste) = &job {
                        m.focus_after_save = Some((paste.folder, paste.events[0].name.clone()));
                    }
                    m.state = State::Sending;
                    self.job = Some(job);
                }
            }
            State::Create(retry) => {
                if LIB_EDIT.matches(key) || LIB_BULK.matches(key) || OPEN.matches(key) {
                    self.writing = Some(create(retry.as_ref()));
                }
            }
            State::Delete(items, at) => {
                if LIB_CONFIRM.matches(key) {
                    let selected = std::mem::take(items);
                    m.state = State::Sending;
                    self.job = Some(Job::Manage(Change::Remove(selected)));
                } else if code == keys::ROW_DOWN {
                    *at = (*at + 1).min(items.len() - 1);
                } else if code == keys::ROW_UP {
                    *at = at.saturating_sub(1);
                }
            }
            State::List => {
                m.notice = None;
                if m.preview.scroll(key) {
                    return;
                }
                if FILTER.matches(key) {
                    m.target = (m.target + 1) % 3;
                    m.at = 0;
                    m.preview.reset();
                    m.clear_marks();
                    return;
                }
                if LIB_ALL.matches(key) && self.fetch == Refresh::Idle {
                    let all = m.marks.len() == n;
                    m.clear_marks();
                    if !all {
                        m.marks = items.iter().map(|i| i.event.key).collect();
                    }
                    return;
                }
                if let Some(at) = palette::moved(key, Some(m.at), n) {
                    m.move_to(at, &items);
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
                        m.clear_marks();
                        m.preview.reset();
                    }
                    keys::ROW_DOWN if n > 0 => m.move_to((m.at + 1) % n, &items),
                    keys::ROW_UP if n > 0 => m.move_to((m.at + n - 1) % n, &items),
                    keys::LIB_SEARCH => {
                        m.state = State::Search;
                        m.clear_marks();
                        m.preview.reset();
                    }
                    _ if self.fetch != Refresh::Idle => {
                        m.notice = Some(format!("{REFRESH} reload library before editing"))
                    }
                    keys::LIB_HISTORY => {
                        if self.local.library.is_empty() {
                            m.notice = Some("No saved edits or deletions yet".into());
                        } else {
                            m.state = State::History(history::Browser::default());
                        }
                    }
                    keys::LIB_RANGE if n > 0 => {
                        let was_range = m.anchor.is_some();
                        m.clear_marks();
                        if !was_range {
                            m.anchor = Some(m.at);
                            m.move_to(m.at, &items);
                        }
                    }
                    keys::LIB_MARKS if n > 0 => {
                        let was_marked = m.anchor.is_none() && !m.marks.is_empty();
                        m.clear_marks();
                        if !was_marked {
                            m.marks.insert(items[m.at].event.key);
                        }
                    }
                    keys::LIB_MARK if n > 0 => {
                        if m.anchor.take().is_none() {
                            let key = items[m.at].event.key;
                            if !m.marks.insert(key) {
                                m.marks.remove(&key);
                            }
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
                            m.state = State::Review(Box::new(Review::paste(
                                folder,
                                &self.collection.yanked,
                            )));
                        } else {
                            m.notice = Some("No library folders available".into());
                        }
                    }
                    keys::LIB_DELETE
                    | keys::COMMAND
                    | keys::LIB_YANK
                    | keys::LIB_EDIT
                    | keys::LIB_BULK
                    | keys::OPEN
                        if n > 0 =>
                    {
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
                            m.clear_marks();
                        } else if code == keys::LIB_DELETE {
                            m.state = State::Delete(selected, 0);
                        } else {
                            let mut review = Review::edit(selected);
                            if code == keys::COMMAND {
                                review.command = Some(palette::Palette::adjustments());
                            } else {
                                self.writing = Some(review.writing());
                            }
                            m.state = State::Review(Box::new(review));
                        }
                    }
                    keys::NAME | keys::LIB_APPEND | keys::LIB_INSERT | keys::LIB_CHANGE => {
                        if !m.marks.is_empty() {
                            m.notice = Some(format!(
                                "{LIB_EDIT} edit marked names · {BACK} clear selection"
                            ));
                        } else if let Some(item) = picked {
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
                    keys::LIB_ADD => {
                        self.writing = Some(create(None));
                        m.state = State::Create(None);
                    }
                    _ => {}
                }
            }
            State::Sending | State::History(_) => {}
        }
    }

    pub fn managed(&mut self, result: Result<String, String>) {
        self.fetch = Refresh::Requested;
        if let Mode::Manage(m) = &mut self.mode {
            m.state = State::List;
            m.clear_marks();
            m.preview.reset();
            if result.is_err() {
                m.focus_after_save = None;
            }
            m.notice = Some(result.unwrap_or_else(|e| e));
        }
    }
}
