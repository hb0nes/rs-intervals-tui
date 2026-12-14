//! Review original templates or pending copies before sending any changes.
use super::*;

enum Target {
    Originals(Vec<Item>),
    Copies(Paste),
}

pub(super) struct Review {
    target: Target,
    current: Vec<PlanEvent>,
    at: usize,
    preview: Preview,
    retry: Option<String>,
    problem: Option<String>,
}

impl Review {
    fn new(target: Target, current: Vec<PlanEvent>) -> Self {
        Self {
            target,
            current,
            at: 0,
            preview: Preview::default(),
            retry: None,
            problem: None,
        }
    }

    pub fn edit(items: Vec<Item>) -> Self {
        let current = items.iter().map(|i| i.event.clone()).collect();
        Self::new(Target::Originals(items), current)
    }

    pub fn rename(item: Item, event: PlanEvent) -> Self {
        Self::new(Target::Originals(vec![item]), vec![event])
    }

    pub fn paste(folder: &Folder, source: &[PlanEvent]) -> Self {
        let paste = Paste::new(folder, source);
        let current = paste.events.clone();
        Self::new(Target::Copies(paste), current)
    }

    fn original(&self, i: usize) -> &PlanEvent {
        match &self.target {
            Target::Originals(items) => &items[i].event,
            Target::Copies(paste) => &paste.events[i],
        }
    }

    fn changed(&self) -> usize {
        self.current
            .iter()
            .enumerate()
            .filter(|(i, e)| !self.original(*i).same(e))
            .count()
    }

    pub fn writing(&self) -> Writing {
        let mut writing = Writing::new(self.current[0].clone(), None);
        writing.text = self.retry.clone().unwrap_or_else(|| {
            if self.current.len() == 1 {
                return self.current[0].template_file();
            }
            self.current
                .iter()
                .enumerate()
                .map(|(i, e)| format!("### workout {}\n{}", i + 1, e.template_file()))
                .collect::<Vec<_>>()
                .join("\n")
        });
        writing
    }

    pub fn written(&mut self, result: Result<Option<String>, String>, zones: &Zones) -> bool {
        let text = match result {
            Ok(Some(text)) => text,
            Ok(None) => {
                return self.retry.is_none()
                    && matches!(self.target, Target::Originals(_))
                    && self.changed() == 0;
            }
            Err(err) => {
                self.problem = Some(err);
                return false;
            }
        };
        match crate::workout::read_templates(&text, &self.current, zones) {
            Ok(events) => {
                self.preview.reset();
                self.at = events
                    .iter()
                    .zip(&self.current)
                    .position(|(a, b)| !a.same(b))
                    .unwrap_or(self.at);
                self.current = events;
                self.retry = None;
                self.problem = None;
            }
            Err(err) => {
                self.problem = Some(err);
                self.retry = Some(text);
            }
        }
        false
    }

    pub fn footer(&self) -> String {
        if let Some(err) = &self.problem {
            return err.clone();
        }
        match &self.target {
            Target::Copies(_) => "Creates new templates. Originals stay in place.".into(),
            Target::Originals(_) => {
                format!("{} changed · Save directly to the library?", self.changed())
            }
        }
    }

    pub fn draw(&self, buf: &mut Buffer, area: Rect) {
        let n = self.current.len();
        let (title, action) = match &self.target {
            Target::Copies(paste) => (
                format!("Paste {} into {}", count(n, "template"), paste.name),
                format!("{LEFT}/{RIGHT} folder · {OPEN} paste"),
            ),
            Target::Originals(_) => (
                format!(
                    "Update {} · {} changed",
                    count(n, "library template"),
                    self.changed()
                ),
                format!("{OPEN} save changes"),
            ),
        };
        let keys = if self.retry.is_some() {
            format!("{LIB_EDIT} fix text · {BACK} cancel")
        } else {
            format!("{ROW_DOWN}/{ROW_UP} inspect · {LIB_EDIT} edit · {action} · {BACK} cancel")
        };
        let inner = sheet::frame(buf, area, (&title, &keys), area.height.min(36));
        let content = Rect::new(
            inner.x + 1,
            inner.y,
            inner.width.saturating_sub(2),
            inner.height,
        );
        let (room, preview) = Preview::split(content, n);
        let start = (self.at + 1).saturating_sub(room);
        for (i, e) in self.current.iter().enumerate().skip(start).take(room) {
            let r = Rect {
                y: content.y + (i - start) as u16,
                height: 1,
                ..content
            };
            let old = self.original(i);
            let symbol = match self.target {
                Target::Copies(_) => "+",
                _ if !old.same(e) => "~",
                _ => " ",
            };
            let time = if old.metrics.secs == e.metrics.secs {
                clock(e.metrics.secs)
            } else {
                format!("{} → {}", clock(old.metrics.secs), clock(e.metrics.secs))
            };
            let cursor = if self.at == i { "▶" } else { " " };
            let left = Rect {
                width: r.width.saturating_sub(time.len() as u16 + 2),
                ..r
            };
            Paragraph::new(Line::styled(format!("{cursor}{symbol} {}", e.name), EASY))
                .render(left, buf);
            Paragraph::new(Line::raw(time).right_aligned()).render(r, buf);
            if self.at == i {
                buf.set_style(r, Style::new().bg(TINT).bold());
            }
        }
        let old = self.original(self.at);
        let e = &self.current[self.at];
        if old.same(e) {
            self.preview.workout(buf, preview, e, "");
        } else {
            let mut lines = vec![];
            for (label, a, b, color) in [("Before", old, e, HARD), ("After", e, old, EASY)] {
                lines.push(Line::styled(
                    format!("{label} · {}", a.name),
                    Style::new().fg(color).bold(),
                ));
                let other: Vec<_> = b.description.lines().collect();
                for (i, line) in a
                    .description
                    .lines()
                    .enumerate()
                    .filter(|(_, l)| !l.trim().is_empty())
                {
                    lines.push(Line::from(sheet::diff(
                        line,
                        other.get(i).copied().unwrap_or(""),
                        color,
                    )));
                }
            }
            let folder = match &self.target {
                Target::Originals(items) => &items[self.at].name,
                Target::Copies(p) => &p.name,
            };
            self.preview
                .draw(buf, preview, &format!("Changes · {folder}"), lines);
        }
    }

    pub fn press(
        &mut self,
        key: KeyEvent,
        folders: &[&Folder],
        source: &[PlanEvent],
    ) -> Option<Job> {
        if self.retry.is_some() || self.preview.scroll(key) {
            return None;
        }
        let n = self.current.len();
        let code = crate::planner::letter(key.code);
        if matches!(code, keys::ROW_UP | keys::ROW_DOWN) {
            self.at = (self.at + if code == keys::ROW_DOWN { 1 } else { n - 1 }) % n;
            self.preview.reset();
        }
        match &mut self.target {
            Target::Copies(paste) => {
                let Some(index) = folders.iter().position(|f| f.id == paste.folder) else {
                    self.problem = Some("Folder missing. Reload the library.".into());
                    return None;
                };
                if matches!(code, keys::LEFT | keys::RIGHT) {
                    let shift = if code == keys::LEFT {
                        folders.len() - 1
                    } else {
                        1
                    };
                    let next = Paste::new(folders[(index + shift) % folders.len()], source);
                    for ((current, old), new) in
                        self.current.iter_mut().zip(&paste.events).zip(&next.events)
                    {
                        if current.name == old.name {
                            current.name = new.name.clone();
                        }
                    }
                    *paste = next;
                    self.problem = None;
                    self.preview.reset();
                }
                if OPEN.matches(key) {
                    let mut names: BTreeSet<_> =
                        folders[index].workouts.iter().map(|e| &e.name).collect();
                    if let Some(e) = self.current.iter().find(|e| !names.insert(&e.name)) {
                        self.problem =
                            Some(format!("{} already exists · {TEXT} rename copies", e.name));
                        return None;
                    }
                    paste.events = std::mem::take(&mut self.current);
                    return Some(Job::PasteTemplates(std::mem::take(paste)));
                }
            }
            Target::Originals(items) if OPEN.matches(key) => {
                let updates: Vec<_> = items
                    .iter()
                    .zip(&self.current)
                    .filter(|(i, e)| !i.event.same(e))
                    .map(|(i, e)| (i.clone(), e.clone()))
                    .collect();
                if !updates.is_empty() {
                    return Some(Job::Manage(Change::Update(updates)));
                }
                self.problem = Some(format!("No changes · {TEXT} edit · {BACK} back"));
            }
            _ => {}
        }
        None
    }
}
