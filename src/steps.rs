//! The step editor: one workout as a table of steps that plus and minus adjust.

use ratatui::{
    buffer::Buffer,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Paragraph, Widget},
};
use tui_input::Input;

use crate::keys::labels::*;
use crate::{
    adjust::follow,
    data::{Target, Zones},
    days::{clock, profile},
    detail,
    draft::At,
    keys,
    planner::{letter, type_into},
    script::{Piece, Role, Script, Size, show_target, size, target},
    sheet,
    ui::{self, ACCENT, MUTED, ORANGE, PLAN, TINT},
    workout::PlanEvent,
};

/// What a new workout and a new step start as.
pub const DEFAULT_NAME: &str = "Easy 30m";
pub const STEADY: &str = "- 30m 70-76% Pace";
const REST: &str = "- 1m 1-60% Pace intensity=rest";
fn no_pace() -> String {
    format!("No pace to adjust · {TYPE} types one · {TEXT} edits the text")
}

/// A workout being edited. Every change goes into its text, so what the table doesn't show
/// stays as it is.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Linked {
    compact: String,
    first: usize,
    last: usize,
    count: usize,
    name: String,
    origin_name: String,
    origin_text: String,
    automatic: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Group {
    rows: std::ops::Range<usize>,
    lines: std::ops::Range<usize>,
    count: usize,
    blocks: bool,
}

#[derive(Clone)]
struct State {
    group: Option<Group>,
    script: Script,
    event: PlanEvent,
    origin: (String, Script),
    at: usize,
    pace: bool,
}
pub struct Editor {
    group: Option<Group>,
    anchor: Option<usize>,
    register: Option<(bool, Vec<String>)>,
    pending_g: bool,
    count: u32,
    last_adjust: Option<(bool, i32, u32)>,
    undo: Vec<State>,
    redo: Vec<State>,
    /// As opened, and as the edits leave it.
    base: PlanEvent,
    pub event: PlanEvent,
    /// Where the cursor was when it opened.
    pub from: At,
    /// Not a workout yet, so there is nothing to compare with.
    fresh: bool,
    automatic: bool,
    script: Script,
    /// The name follows the steps from here.
    origin: (String, Script),
    at: usize,
    /// On the pace rather than on the duration.
    pace: bool,
    typing: Option<(Typing, Input)>,
    notice: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Typing {
    Value,
    Name,
}

/// What a line of the table edits.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Row {
    Reps(usize),
    Step(usize, usize),
}

pub enum Pressed {
    Stay,
    Keep,
    Drop,
    /// On to the text editor.
    Text,
}

impl Editor {
    /// Starts on the repeat count, or on the first step without one. `None` without steps.
    pub fn new(event: PlanEvent, from: At, fresh: bool) -> Option<Self> {
        let script = Script::parse(&event.description);
        let mut editor = Self {
            group: None,
            anchor: None,
            register: None,
            pending_g: false,
            count: 0,
            last_adjust: None,
            undo: vec![],
            redo: vec![],
            base: event.clone(),
            origin: (event.name.clone(), script.clone()),
            event,
            from,
            fresh,
            automatic: false,
            script,
            at: 0,
            pace: false,
            typing: None,
            notice: None,
        };
        let rows = editor.rows();
        let reps = rows.iter().position(|row| matches!(row, Row::Reps(_)));
        editor.at = reps.unwrap_or(0);
        (!rows.is_empty()).then_some(editor)
    }

    pub fn linked(&self) -> Option<Linked> {
        let group = self.group.as_ref()?;
        Some(Linked {
            compact: self.script.text(),
            first: group.rows.start,
            last: group.rows.end - 1,
            count: group.count,
            name: self.event.name.clone(),
            origin_name: self.origin.0.clone(),
            origin_text: self.origin.1.text(),
            automatic: self.default_name(),
        })
    }

    // Rebuild the selection through the same checks as a visual repeat.
    // Stale or invalid local data must never change the workout text.
    pub fn relink(&mut self, saved: &Linked) {
        if !(2..=99).contains(&saved.count) || saved.first > saved.last {
            return;
        }
        let mut candidate = Self::new(self.event.clone(), self.from, self.fresh).unwrap();
        candidate.script = Script::parse(&saved.compact);
        if saved.last >= candidate.rows().len() {
            return;
        }
        candidate.anchor = Some(saved.first);
        candidate.at = saved.last;
        let Some(group) = candidate.nested(saved.count) else {
            return;
        };
        candidate.group = Some(group);
        if candidate.expanded_count() > 2048
            || candidate.expanded_text().trim_end() != self.event.description.trim_end()
        {
            return;
        }
        self.group = candidate.group;
        self.script = candidate.script;
        self.at = saved.first;
        self.origin = if saved.name == self.event.name {
            self.automatic = saved.automatic;
            (saved.origin_name.clone(), Script::parse(&saved.origin_text))
        } else {
            (self.event.name.clone(), self.script.clone())
        };
    }

    /// Goes on with the workout as it was edited as text meanwhile.
    pub fn resume(self, event: PlanEvent) -> Option<Self> {
        let linked = self.linked();
        let base = self.base;
        let mut undo = self.undo;
        undo.push(State {
            group: self.group,
            script: self.script,
            event: self.event,
            origin: self.origin,
            at: self.at,
            pace: self.pace,
        });
        Self::new(event, self.from, self.fresh).map(|mut editor| {
            if let Some(link) = linked {
                editor.relink(&link);
            }
            Self {
                base,
                undo,
                ..editor
            }
        })
    }

    fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        for (b, block) in self.script.blocks.iter().enumerate() {
            rows.extend(block.reps.is_some().then_some(Row::Reps(b)));
            rows.extend((0..block.steps.len()).map(|s| Row::Step(b, s)));
        }
        rows
    }

    fn row(&self) -> Row {
        self.rows()[self.at]
    }

    fn piece(&self, block: usize, step: usize) -> &Piece {
        &self.script.blocks[block].steps[step]
    }

    pub fn set_notice(&mut self, message: String) {
        self.notice = Some(message);
    }
    pub fn typing(&self) -> bool {
        self.typing.is_some()
    }
    fn snapshot(&self) -> State {
        State {
            group: self.group.clone(),
            script: self.script.clone(),
            event: self.event.clone(),
            origin: self.origin.clone(),
            at: self.at,
            pace: self.pace,
        }
    }
    fn restore(&mut self, state: State) {
        self.anchor = None;
        self.count = 0;
        self.pending_g = false;
        self.event = state.event;
        self.script = state.script;
        self.group = state.group;
        self.origin = state.origin;
        self.at = state.at;
        self.pace = state.pace;
    }
    pub fn press(&mut self, key: KeyEvent, zones: &Zones) -> Pressed {
        let before = self.snapshot();
        let redo = REDO.matches(key);
        if self.typing.is_none() && (UNDO.matches(key) || redo) {
            let (from, to) = if redo {
                (&mut self.redo, &mut self.undo)
            } else {
                (&mut self.undo, &mut self.redo)
            };
            if let Some(state) = from.pop() {
                to.push(before);
                self.restore(state);
                self.notice = None;
            } else {
                self.notice = Some(
                    if redo {
                        "Nothing to redo"
                    } else {
                        "Nothing to undo"
                    }
                    .into(),
                );
            }
            return Pressed::Stay;
        }
        let result = self.input(key, zones);
        if self.group.is_some() && self.expanded_count() > 2048 {
            self.restore(before);
            self.notice = Some("Set exceeds 2048 steps · reduce the count".into());
            return Pressed::Stay;
        }
        if !before.event.same(&self.event) || before.group != self.group {
            self.undo.push(before);
            self.redo.clear();
        }
        result
    }
    fn input(&mut self, key: KeyEvent, zones: &Zones) -> Pressed {
        self.notice = None;
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        let stop = STOP.matches(key);
        if let Some((what, input)) = &mut self.typing {
            match key.code {
                keys::BACK => self.typing = None,
                _ if stop => self.typing = None,
                keys::OPEN => {
                    let (what, text) = (*what, input.value().trim().to_string());
                    if self.typed(what, &text) {
                        self.typing = None;
                        self.update(zones);
                    }
                }
                _ => type_into(input, key),
            }
            return Pressed::Stay;
        }
        let code = letter(key.code);
        if let KeyCode::Char(d @ '0'..='9') = code
            && !control
        {
            self.count = (self.count * 10 + d.to_digit(10).unwrap()).min(99);
            return Pressed::Stay;
        }
        let n = std::mem::take(&mut self.count);
        let gg = std::mem::take(&mut self.pending_g);
        match code {
            _ if stop => return Pressed::Drop,
            _ if control => {}
            keys::BACK if self.anchor.take().is_some() || n > 0 || gg => return Pressed::Stay,
            keys::BACK | keys::CLOSE => return Pressed::Drop,
            keys::EXPAND if self.group.is_some() => {
                let group = self.group.take().unwrap();
                if self.at >= group.rows.end {
                    self.at += group.rows.len() * (group.count - 1);
                }
                self.script = Script::parse(&self.event.description);
                if !self.default_name() {
                    self.origin = (self.event.name.clone(), self.script.clone());
                }
                self.anchor = None;
            }
            keys::LESS | keys::MORE if self.group.is_some() => {
                let group = self.group.as_mut().unwrap();
                group.count = if code == keys::LESS {
                    group.count.saturating_sub(1).max(2)
                } else {
                    (group.count + 1).min(99)
                };
            }
            keys::DELETE
            | keys::YANK
            | keys::PASTE
            | keys::GROUP
            | keys::ADD
            | keys::ABOVE
            | keys::DOWN
            | keys::UP
            | keys::VISUAL
                if self.group.is_some() =>
            {
                self.notice = Some(format!(
                    "Linked set · {EXPAND} expands copies before structural edits · {UNDO} undo"
                ));
            }
            keys::VISUAL => {
                if self.anchor.take().is_none() {
                    self.anchor = Some(self.at)
                }
            }
            keys::FIRST if gg => self.at = 0,
            keys::FIRST => self.pending_g = true,
            keys::LAST => self.at = self.rows().len() - 1,
            keys::YANK => self.yank_steps(false),
            keys::DELETE if self.anchor.is_some() => self.yank_steps(true),
            keys::PASTE => self.paste_steps(),
            keys::DOWN | keys::UP => self.reorder(code == keys::DOWN),
            keys::ABOVE => self.add_above(),
            keys::GROUP if self.anchor.is_some() => self.group(n.max(2)),
            keys::REPEAT => {
                if let Some((pace, by, times)) = self.last_adjust {
                    self.pace = pace;
                    self.adjust_many(by, if n == 0 { times } else { n })
                }
            }
            keys::OPEN => return Pressed::Keep,
            keys::TEXT => return Pressed::Text,
            KeyCode::Char(c @ (keys::J | keys::K)) => {
                let len = self.rows().len();
                let by = n.max(1) as usize % len;
                self.at = (self.at + if c == keys::J { by } else { len - by }) % len;
            }
            keys::LEFT => self.pace = false,
            keys::RIGHT => self.pace = true,
            keys::INCREASE | keys::PLUS_ALT => self.adjust_many(1, n.max(1)),
            keys::DECREASE | keys::MINUS_ALT => self.adjust_many(-1, n.max(1)),
            keys::TYPE | keys::APPEND | keys::INSERT | keys::CHANGE => {
                let mut input: Input = if code == keys::CHANGE {
                    Input::default()
                } else {
                    self.value().into()
                };
                if code == keys::INSERT {
                    input.handle(tui_input::InputRequest::GoToStart);
                }
                self.typing = Some((Typing::Value, input));
            }
            keys::NAME => {
                self.typing = Some((Typing::Name, self.event.name.clone().into()));
            }
            keys::ADD => self.add(),
            keys::GROUP => self.repeat(),
            keys::DELETE => self.delete(),
            _ => {}
        }
        self.update(zones);
        Pressed::Stay
    }

    fn default_name(&self) -> bool {
        (self.fresh || self.automatic)
            && self.origin.0 == DEFAULT_NAME
            && self.origin.1.text() == STEADY
    }

    /// Takes the text's numbers over into the workout, and the name along with them.
    fn update(&mut self, zones: &Zones) {
        self.at = self.at.min(self.rows().len() - 1);
        self.anchor = self.anchor.map(|i| i.min(self.rows().len() - 1));
        if self.group.is_some() && self.expanded_count() > 2048 {
            return;
        }
        let text = self.expanded_text();
        let event = if text == self.base.description {
            self.base.clone()
        } else {
            self.base.with_text(text, zones)
        };
        let mut name = follow(&self.origin.0, &self.origin.1, &self.script);
        if self.default_name() {
            let size = if self.rows().len() == 1 {
                let piece = self.piece(0, 0);
                self.script.lines[piece.line][piece.size_at.clone()].to_owned()
            } else if event.metrics.secs > 0. {
                crate::script::show_size(Size::Secs(event.metrics.secs.round() as u32))
            } else {
                String::new()
            };
            let kind =
                if self.rows().len() == 1 && event.metrics.zones[2..].iter().sum::<f64>() == 0. {
                    "Easy"
                } else {
                    "Run"
                };
            name = format!("{kind} {size}").trim_end().to_owned();
        } else if let Some(g) = &self.group
            && g.blocks
            && let Row::Reps(b) = self.rows()[g.rows.start]
        {
            let count = format!("{}x", self.script.blocks[b].count());
            if let Some((at, _)) = name.match_indices(&count).find(|(i, _)| {
                (*i == 0 || name[..*i].ends_with(char::is_whitespace))
                    && name[*i + count.len()..].starts_with(|c: char| c.is_ascii_digit())
            }) {
                name.insert_str(at, &format!("{}x ", g.count));
            }
        }
        self.event = PlanEvent {
            name,
            start: self.event.start,
            ..event
        };
    }

    /// The text of the field under the cursor.
    fn value(&self) -> String {
        match self.row() {
            Row::Reps(b) => self.script.blocks[b].count().to_string(),
            Row::Step(b, s) => {
                let piece = self.piece(b, s);
                let at = if self.pace {
                    piece.pace_at.clone()
                } else {
                    Some(piece.size_at.clone())
                };
                at.map_or(String::new(), |at| self.script.lines[piece.line][at].into())
            }
        }
    }

    fn adjust_many(&mut self, by: i32, n: u32) {
        for _ in 0..n {
            self.adjust(by)
        }
        self.last_adjust = Some((self.pace, by, n));
    }
    fn range(&self) -> std::ops::RangeInclusive<usize> {
        let a = self.anchor.unwrap_or(self.at);
        a.min(self.at)..=a.max(self.at)
    }
    fn selected_lines(&self) -> Option<(bool, std::ops::Range<usize>)> {
        let rows = self.rows();
        let range = self.range();
        let start = rows[*range.start()];
        let end = rows[*range.end()];
        match (start, end) {
            (Row::Reps(b), Row::Reps(c)) if b == c => {
                Some((true, self.script.blocks[b].lines.clone()))
            }
            (Row::Step(b, i), Row::Step(c, j)) => {
                let a = self.piece(b, i).line;
                let last = self.piece(c, j).line;
                if b != c && self.script.blocks[b..=c].iter().any(|b| b.reps.is_some()) {
                    return None;
                }
                if self.script.lines[a..=last]
                    .iter()
                    .any(|l| !l.trim().is_empty() && !l.trim().starts_with(['-', '*']))
                {
                    return None;
                }
                Some((false, a..last + 1))
            }
            _ => None,
        }
    }
    fn yank_steps(&mut self, delete: bool) {
        let Some((block, range)) = self.selected_lines() else {
            self.notice = Some("Select steps or one repeat heading".into());
            return;
        };
        let lines = self.script.lines[range.clone()].to_vec();
        if delete {
            let mut script = self.script.clone();
            let full = script.blocks.iter().position(|b| {
                b.steps.iter().all(|p| range.contains(&p.line))
                    && b.steps.first().is_some_and(|p| p.line == range.start)
                    && b.steps.last().is_some_and(|p| p.line + 1 == range.end)
            });
            if let Some(b) = full {
                script.remove_block(b)
            } else {
                script.remove(range);
            }
            if script.blocks.is_empty() {
                self.notice = Some("The last step stays".into());
                return;
            }
            self.script = script;
            self.at = *self.range().start();
        } else {
            self.notice = Some(format!("Yanked · {PASTE} paste"));
        }
        self.register = Some((block, lines));
        self.anchor = None;
    }
    fn paste_steps(&mut self) {
        let Some((block, lines)) = &self.register else {
            self.notice = Some("Yank a step first".into());
            return;
        };
        let row = self.row();
        let (Row::Step(b, _) | Row::Reps(b)) = row;
        let mut copy: Vec<_> = lines.iter().map(String::as_str).collect();
        if *block || matches!(row, Row::Reps(_)) {
            let at = self.script.blocks[b].lines.end;
            copy.insert(0, "");
            self.at = self
                .rows()
                .iter()
                .take_while(|r| match r {
                    Row::Step(i, _) | Row::Reps(i) => *i <= b,
                })
                .count();
            self.script.insert(at, &copy);
        } else if let Row::Step(b, s) = row {
            copy.retain(|l| !l.trim().is_empty());
            let at = self.piece(b, s).line + 1;
            self.script.insert(at, &copy);
            self.at += 1;
        }
        self.anchor = None;
    }
    fn add_above(&mut self) {
        match self.row() {
            Row::Reps(b) => self
                .script
                .insert(self.script.blocks[b].lines.start, &[STEADY, ""]),
            Row::Step(b, s) => {
                let at = self.piece(b, s).line;
                let text = self.script.lines[at].clone();
                self.script.insert(at, &[&text])
            }
        }
        self.anchor = None;
    }
    fn expanded_count(&self) -> usize {
        let mut row = 0;
        let mut total = 0;
        for block in &self.script.blocks {
            let header = row;
            row += usize::from(block.reps.is_some());
            for _ in &block.steps {
                let times = self
                    .group
                    .as_ref()
                    .filter(|g| g.rows.contains(&row) || g.rows.contains(&header))
                    .map_or(1, |g| g.count);
                total += times * block.count() as usize;
                row += 1;
            }
        }
        total
    }

    fn expanded_text(&self) -> String {
        let Some(g) = &self.group else {
            return self.script.text();
        };
        let mut lines = self.script.lines.clone();
        let body = lines[g.lines.clone()].join("\n");
        let copies = vec![body; g.count].join(if g.blocks { "\n\n" } else { "\n" });
        lines.splice(g.lines.clone(), [copies]);
        lines.join("\n")
    }

    // Intervals accepts flat repeats. Keep a linked selection here and
    // expand copies for metrics, text editing and the calendar.
    fn nested(&self, count: usize) -> Option<Group> {
        let rows = *self.range().start()..*self.range().end() + 1;
        let table = self.rows();
        let blocks = &self.script.blocks;
        let first = table[rows.start];
        let last = table[rows.end - 1];
        if let (Row::Step(b, _), Row::Step(c, _)) = (first, last)
            && b == c
            && blocks[b].reps.is_some()
        {
            let (_, lines) = self.selected_lines()?;
            return Some(Group {
                rows,
                lines,
                count,
                blocks: false,
            });
        }
        let b = match first {
            Row::Reps(b) => b,
            Row::Step(b, 0) if blocks[b].reps.is_none() => b,
            _ => return None,
        };
        let c = match last {
            Row::Reps(c) => c,
            Row::Step(c, j) if j + 1 == blocks[c].steps.len() => c,
            _ => return None,
        };
        if !blocks[b..=c].iter().any(|b| b.reps.is_some()) {
            return None;
        }
        let end = rows.end
            + if matches!(last, Row::Reps(_)) {
                blocks[c].steps.len()
            } else {
                0
            };
        Some(Group {
            rows: rows.start..end,
            lines: blocks[b].lines.start..blocks[c].lines.end,
            count,
            blocks: true,
        })
    }

    fn group(&mut self, count: u32) {
        if let Some(group) = self.nested(count as usize) {
            self.at = group.rows.start;
            self.group = Some(group);
            self.anchor = None;
            return;
        }
        let Some((false, range)) = self.selected_lines() else {
            self.notice =
                Some("Select steps in one repeat, or whole blocks from their heading".into());
            return;
        };
        let Row::Step(b, _) = self.rows()[*self.range().start()] else {
            return;
        };
        if self.script.blocks[b].reps.is_some() {
            self.notice = Some("Already inside a repeat".into());
            return;
        }
        let mut lines = vec![String::new(), format!("{count}x")];
        lines.extend(
            self.script.lines[range.clone()]
                .iter()
                .filter(|l| !l.trim().is_empty())
                .cloned(),
        );
        lines.push(String::new());
        self.at = *self.range().start();
        self.script.lines.splice(range, lines);
        self.script = Script::parse(&self.script.text());
        self.anchor = None;
    }
    fn reorder(&mut self, down: bool) {
        let row = self.row();
        let (Row::Step(b, _) | Row::Reps(b)) = row;
        let block = &self.script.blocks[b];
        let stride = if down { 1 } else { -1 };
        if let Row::Step(_, s) = row
            && block.steps.len() > 1
        {
            if let Some(other) = s
                .checked_add_signed(stride)
                .and_then(|i| block.steps.get(i))
            {
                self.script.lines.swap(block.steps[s].line, other.line);
                self.at = self.at.saturating_add_signed(stride);
            } else {
                self.notice = Some("At block edge · move the repeat by its heading".into());
            }
        } else if let Some(other) = b
            .checked_add_signed(stride)
            .and_then(|i| self.script.blocks.get(i))
        {
            let (a, z) = if down { (block, other) } else { (other, block) };
            let lines = &self.script.lines;
            let swapped = lines[z.lines.clone()]
                .iter()
                .chain(&lines[a.lines.end..z.lines.start])
                .chain(&lines[a.lines.clone()])
                .cloned()
                .collect::<Vec<_>>();
            self.script
                .lines
                .splice(a.lines.start..z.lines.end, swapped);
            self.at = self.at.saturating_add_signed(
                stride * (other.steps.len() + usize::from(other.reps.is_some())) as isize,
            );
        }
        self.script = Script::parse(&self.script.text());
        self.anchor = None;
    }
    fn adjust(&mut self, by: i32) {
        match self.row() {
            Row::Reps(b) => {
                let n = self.script.blocks[b].count().saturating_add_signed(by);
                self.script
                    .put_count(b, n.clamp(1, crate::script::MAX_REPS));
            }
            Row::Step(b, s) => {
                let piece = self.piece(b, s).clone();
                if !self.pace {
                    let size = resized(piece.size, piece.role, by);
                    self.script.put_size(&piece, size);
                } else if let Some(pace) = piece.pace() {
                    let pace = show_target(&shifted(pace, f64::from(by)));
                    if target(&pace).is_some() {
                        self.script.put_pace(&piece, &pace);
                    } else {
                        self.notice = Some("Target limit reached".into());
                    }
                } else {
                    self.notice = Some(no_pace());
                }
            }
        }
    }

    /// Takes in a typed value; false leaves the field open, with a notice.
    fn typed(&mut self, what: Typing, text: &str) -> bool {
        if what == Typing::Name {
            if text.is_empty() {
                self.notice = Some("The name is empty".into());
                return false;
            }
            self.origin = (text.into(), self.script.clone());
            return true;
        }
        let problem = match self.row() {
            Row::Reps(b) => match text.strip_suffix('x').unwrap_or(text).parse::<u32>() {
                Ok(n) if (1..=crate::script::MAX_REPS).contains(&n) => {
                    self.script.put_count(b, n);
                    return true;
                }
                _ => format!("\"{text}\" isn't a number from 1 to 99"),
            },
            Row::Step(b, s) if self.pace => {
                let piece = self.piece(b, s).clone();
                let number = text.ends_with(|c: char| c.is_ascii_digit());
                let full = match text {
                    _ if text.starts_with(['z', 'Z']) => text.to_string(),
                    _ if text.contains(':') && number => format!("{text}/km"),
                    _ if number => format!("{text}%"),
                    _ => text.to_string(),
                };
                if target(&full).is_some() {
                    self.script.put_pace(&piece, &full);
                    return true;
                }
                format!("\"{text}\" isn't a pace like 72-76, z2 or 5:30")
            }
            Row::Step(b, s) => {
                let piece = self.piece(b, s).clone();
                // A number alone is minutes, the unit of nearly every step.
                if let Some(size) = size(text).or_else(|| {
                    text.bytes()
                        .all(|c| c.is_ascii_digit())
                        .then(|| size(&format!("{text}m")))
                        .flatten()
                }) {
                    match size {
                        Size::Meters(_) => self.script.put_distance(&piece, text),
                        Size::Secs(_) => self.script.put_size(&piece, size),
                    };
                    return true;
                }
                format!("\"{text}\" isn't a duration like 12m, 1m30s or 2km")
            }
        };
        self.notice = Some(problem);
        false
    }

    /// Adds a step: another of the same, or a steady one between warm-up and cool-down.
    fn add(&mut self) {
        let (b, s) = match self.row() {
            Row::Reps(b) => (b, 0),
            Row::Step(b, s) => (b, s),
        };
        let piece = self.piece(b, s).clone();
        let block = self.script.blocks[b].lines.clone();
        match piece.role {
            Role::Warmup => self.script.insert(block.end, &["", STEADY]),
            Role::Cooldown => {
                self.script.insert(block.start, &[STEADY, ""]);
                return;
            }
            _ => {
                let line = self.script.lines[piece.line].clone();
                self.script.insert(piece.line + 1, &[&line]);
            }
        }
        self.at += 1;
    }

    fn unwrap_repeat(&mut self, b: usize) {
        let block = &self.script.blocks[b];
        let (line, at, _) = block.reps.clone().unwrap();
        let mut heading = self.script.lines[line].clone();
        heading.replace_range(at.start..at.end + 1, "");
        if heading.trim().is_empty() {
            self.script.remove(line..line + 1);
        } else {
            self.script.lines[line] = heading.trim().into();
            self.script = Script::parse(&self.script.text());
        }
        self.pace = false;
        self.notice = Some(format!("Repeat removed · steps kept · {UNDO} undo"));
    }

    /// Makes the step a repeat of itself with a rest.
    fn repeat(&mut self) {
        let (Row::Reps(b) | Row::Step(b, _)) = self.row();
        let block = &self.script.blocks[b];
        if matches!(self.row(), Row::Reps(_)) {
            self.unwrap_repeat(b);
        } else if block.reps.is_some() {
            self.notice = Some(format!("Use {GROUP} on the count to unwrap"));
        } else if let [piece] = &block.steps[..]
            && piece.role == Role::Steady
        {
            let line = piece.line;
            self.script.insert(line + 1, &[REST]);
            self.script.insert(line, &["2x"]);
        } else {
            self.notice = Some(format!(
                "Only a step on its own can repeat · {TEXT} edits the text"
            ));
        }
    }

    fn delete(&mut self) {
        if let Row::Reps(b) = self.row()
            && self.script.blocks.len() == 1
        {
            self.unwrap_repeat(b);
            return;
        }
        if let Row::Step(b, _) = self.row()
            && self.script.blocks[b].steps.len() == 1
            && self.script.blocks[b].reps.is_some()
            && self.script.blocks.len() > 1
        {
            // The final child removes the heading too. Preserve both for paste.
            self.at -= 1;
        }
        self.yank_steps(true);
    }

    /// What the keys do, or what is being typed.
    pub fn footer(&self) -> Vec<Span<'static>> {
        let bold = Style::new().fg(ORANGE).bold();
        if let Some((what, _)) = &self.typing {
            let label = match what {
                Typing::Name => " Name  ",
                Typing::Value => " Value  ",
            };
            let mut spans = vec![ui::badge(label.trim(), ui::EASY), Span::raw(" ")];

            let hint = self
                .notice
                .clone()
                .unwrap_or_else(|| format!("{OPEN} set · {BACK} back"));
            spans.push(Span::styled(format!("  {hint}"), MUTED));
            return spans;
        }
        match &self.notice {
            Some(notice) => vec![Span::styled(format!(" {notice}"), bold)],
            None => vec![
                if self.anchor.is_some() {
                    ui::badge("VISUAL", ui::FATIGUE)
                } else if self.group.is_some() {
                    ui::badge("SET", ui::EASY)
                } else {
                    ui::badge("STEP", ui::PLAN)
                },
                Span::styled(
                    format!(
                        " {}/{} {} ",
                        self.at + 1,
                        self.rows().len(),
                        if self.pending_g {
                            "g".into()
                        } else if self.count > 0 {
                            self.count.to_string()
                        } else if matches!(self.row(), Row::Reps(_)) {
                            "reps".into()
                        } else if self.pace {
                            "pace".into()
                        } else {
                            "duration".into()
                        }
                    ),
                    Style::new().fg(PLAN).bold(),
                ),
                Span::raw(
                    if self.group.is_none() && matches!(self.row(), Row::Reps(_)) {
                        format!(
                            "{GROUP} unwrap · {CHANGE} count · {INCREASE}/{DECREASE} adjust · {HELP} help"
                        )
                    } else if self.group.is_some() {
                        format!("{} · {OPEN} keep linked", keys::hints(keys::Scope::Set))
                    } else {
                        format!(
                            "{LEFT}{ROW_DOWN}{ROW_UP}{RIGHT} · {} · {HELP} help",
                            keys::hints(keys::Scope::Step)
                        )
                    },
                ),
            ],
        }
    }

    pub fn draw(&self, zones: &Zones, buf: &mut Buffer, area: Rect) {
        let steps = zones.measure(&self.script.steps()).steps;
        let rows = self.rows();
        let day = self.event.start.format("%a %m-%d");
        let title = format!("{day} · {}", self.event.name);
        let keys = format!("{OPEN} keep · {BACK} drop");
        let inner = sheet::frame(buf, area, (&title, &keys), rows.len() as u16 + 7);
        let line = |y: u16| Rect::new(inner.x + 1, y, inner.width.saturating_sub(2), 1);
        if let Some((Typing::Name, input)) = &self.typing {
            let rect = Rect::new(
                inner.x + 1,
                inner.y.saturating_sub(1),
                inner.width.saturating_sub(2),
                1,
            );
            crate::planner::draw_input(buf, rect, input);
        }
        let bars = Rect {
            height: inner.height.min(2),
            ..line(inner.y)
        };
        self.draw_profile(buf, bars);
        if inner.height >= 5 {
            Paragraph::new(Line::styled(
                "Step           Duration  Target    Pace         Zone",
                MUTED,
            ))
            .render(line(inner.y + 2), buf);
        }
        let room = usize::from(inner.height.saturating_sub(5));
        let top = (self.at + 1).saturating_sub(room);
        for (i, (row, step)) in rows.iter().zip(&steps).enumerate().skip(top).take(room) {
            let y = inner.y + 3 + (i - top) as u16;
            let mut text = detail::step_line(step, zones);
            let mut lit = 0;
            if let Row::Step(b, s) = *row {
                let piece = self.piece(b, s);
                let raw = &self.script.lines[piece.line][piece.size_at.clone()];
                if raw.to_ascii_lowercase().ends_with("mi") {
                    text.spans[1] = Span::raw(format!("{raw:>7}  "));
                }
                if piece.pace().is_none() {
                    let rest = self.script.lines[piece.line][piece.size_at.end..].trim();
                    let rest = if rest.is_empty() { "–" } else { rest };
                    text.spans[2] = Span::styled(format!(" {rest} "), MUTED);
                }
                lit = 1 + usize::from(self.pace);
            }
            if i == self.at && !self.typing() {
                light(&mut text, lit);
            }
            if let Some(g) = &self.group
                && g.rows.contains(&i)
            {
                let marker = if i == g.rows.start {
                    format!("{}x ", g.count)
                } else if i + 1 == g.rows.end {
                    " ╰ ".into()
                } else {
                    " │ ".into()
                };
                if step.reps.is_none() {
                    let width = text.spans[0].width().saturating_sub(marker.chars().count());
                    text.spans[0].content =
                        format!("{:<width$}", text.spans[0].content.trim_end()).into();
                }
                text.spans
                    .insert(0, Span::styled(marker, Style::new().fg(ACCENT).bold()));
                lit += 1;
            }
            let indent = 2 * u16::from(step.depth);
            let place = line(y);
            let place = Rect {
                x: place.x + indent,
                width: place.width.saturating_sub(indent),
                ..place
            };
            if self.range().contains(&i) {
                buf.set_style(Rect::new(inner.x, y, inner.width, 1), Style::new().bg(TINT));
            }
            if i == self.at {
                buf[(inner.x, y)].set_symbol("▶").set_fg(ACCENT);
            }
            let offset = text.spans.iter().take(lit).map(Span::width).sum::<usize>() as u16;
            Paragraph::new(text).render(place, buf);
            if i == self.at
                && let Some((Typing::Value, input)) = &self.typing
            {
                let w = (input.visual_cursor() as u16 + 2).max(8).min(place.width);
                let x = (place.x + offset).min(place.right().saturating_sub(w));
                crate::planner::draw_input(buf, Rect::new(x, y, w, 1), input);
            }
        }
        if inner.height > 3 {
            Paragraph::new(self.totals()).render(line(inner.bottom() - 1), buf);
        }
    }

    fn draw_profile(&self, buf: &mut Buffer, area: Rect) {
        let segments = &self.event.metrics.profile;
        let total: f64 = segments.iter().map(|s| s.0).sum();
        if total <= 0. || area.height == 0 || area.width == 0 {
            return;
        }
        let mut elapsed = 0.;
        let mut x = area.x;
        let mut index = 0;
        let mut row = 0;
        let mut source: Vec<_> = (0..self.rows().len()).collect();
        let expanded;
        let script = if let Some(g) = &self.group {
            let copy = source[g.rows.clone()].repeat(g.count);
            source.splice(g.rows.clone(), copy);
            expanded = Script::parse(&self.event.description);
            &expanded
        } else {
            &self.script
        };
        for block in &script.blocks {
            let header = block.reps.is_some() && self.range().contains(&source[row]);
            row += usize::from(block.reps.is_some());
            for _ in 0..block.count() {
                for step in 0..block.steps.len() {
                    let Some(seg) = segments.get(index) else {
                        return;
                    };
                    elapsed += seg.0;
                    index += 1;
                    let spare = usize::from(area.width).saturating_sub(segments.len());
                    let end = if spare > 0 {
                        area.x + index as u16 + (elapsed / total * spare as f64).round() as u16
                    } else {
                        area.x + (elapsed / total * f64::from(area.width)).round() as u16
                    };
                    let rect = Rect::new(x, area.y, end.saturating_sub(x), area.height);
                    profile(buf, rect, std::slice::from_ref(seg));
                    if header || self.range().contains(&source[row + step]) {
                        buf.set_style(rect, Style::new().bg(TINT));
                        if x < end && area.y > 0 {
                            buf[(x + (end - x) / 2, area.y)]
                                .set_symbol("◆")
                                .set_fg(ACCENT);
                        }
                        for col in x..end {
                            buf[(col, area.bottom() - 1)]
                                .set_style(Style::new().add_modifier(Modifier::UNDERLINED));
                        }
                    }
                    x = end;
                }
            }
            row += block.steps.len()
        }
    }
    /// Time, distance and load, with what they were.
    fn totals(&self) -> Line<'static> {
        let (old, new) = (&self.base.metrics, &self.event.metrics);
        let km = detail::distance;
        let load = |load: Option<f64>| load.map_or("L?".into(), |l| format!("L{l:.0}"));
        let pairs = [
            (clock(old.secs), clock(new.secs)),
            (km(old.meters), km(new.meters)),
            (load(old.load), load(new.load)),
        ];
        let mut spans = Vec::new();
        for (i, (old, new)) in pairs.into_iter().enumerate() {
            if i > 0 {
                spans.push(Span::styled(" · ", MUTED));
            }
            if old != new && !self.fresh {
                spans.push(Span::styled(format!("{old} → "), MUTED));
            }
            spans.push(Span::styled(new, Style::new().fg(PLAN).bold()));
        }
        let easy = clock(new.zones[..2].iter().sum());
        let hard = clock(new.zones[2..].iter().sum());
        spans.push(Span::styled(format!(" · {easy} easy · {hard} hard"), MUTED));
        Line::from(spans)
    }
}

/// Marks one value of a line as the one the keys change, without the blanks around it.
fn light(line: &mut Line<'static>, i: usize) {
    let span = line.spans[i].clone();
    let text = span.content.to_string();
    let start = text.len() - text.trim_start().len();
    let end = start + text.trim().len();
    let on = span.style.fg(ACCENT).add_modifier(Modifier::REVERSED);
    let parts = [
        Span::styled(text[..start].to_string(), span.style),
        Span::styled(text[start..end].to_string(), on),
        Span::styled(text[end..].to_string(), span.style),
    ];
    line.spans.splice(i..=i, parts);
}

/// A minute more or less, for rests 15 seconds, below a minute 5.
fn resized(size: Size, role: Role, by: i32) -> Size {
    match size {
        Size::Secs(secs) => {
            let step = match role {
                Role::Rest => 15,
                _ if secs < 60 || (secs == 60 && by < 0) => 5,
                _ => 60,
            };
            Size::Secs(secs.saturating_add_signed(by * step).max(5.min(secs)))
        }
        Size::Meters(meters) => {
            let small = meters < 1_000.0 || (meters == 1_000.0 && by < 0);
            let step = if small { 100.0 } else { 500.0 };
            Size::Meters((meters + f64::from(by) * step).max(100.0_f64.min(meters)))
        }
    }
}

/// A percent or a zone faster or slower, or five seconds per km. A rest that starts near
/// standing still only moves its upper end.
fn shifted(pace: &Target, by: f64) -> Target {
    let (step, low, high) = match pace.units.as_str() {
        "pace_zone" => (1.0, 1.0, 7.0),
        "%pace" => (1.0, 1.0, 200.0),
        _ => (-5.0, 60.0, 3_600.0),
    };
    let open = pace.units == "%pace" && pace.start.is_some_and(|s| s < 20.0);
    let to = |end: Option<f64>| end.map(|n| (n + by * step).clamp(low, high));
    Target {
        units: pace.units.clone(),
        value: to(pace.value),
        start: if open { pace.start } else { to(pace.start) },
        end: to(pace.end),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script::tests::SUB_T;

    fn zones() -> Zones {
        Zones {
            threshold: Some(3.125),
            ..Zones::default()
        }
    }

    fn editor(name: &str, text: &str) -> Editor {
        let event = crate::draft::tests::event(1, 4, name);
        let at = At {
            date: event.day(),
            pair: 0,
        };
        Editor::new(event.with_text(text.into(), &zones()), at, false).unwrap()
    }

    fn press(editor: &mut Editor, keys: &str) {
        for c in keys.chars() {
            let code = match c {
                '\n' => KeyCode::Enter,
                '\x1b' => KeyCode::Esc,
                '<' => KeyCode::Backspace,
                c => KeyCode::Char(c),
            };
            editor.press(KeyEvent::new(code, KeyModifiers::NONE), &zones());
        }
    }

    #[test]
    fn plus_and_minus_adjust_and_the_name_follows() {
        let text = SUB_T.replace("2x", "8x").replace("12m", "3m");
        let mut e = editor("Sub-T 8x3m", &text);
        press(&mut e, "--");
        assert_eq!(e.event.name, "Sub-T 6x3m");
        assert_eq!(e.event.description, text.replace("8x", "6x"));
        press(&mut e, "j+l-");
        assert_eq!(e.event.name, "Sub-T 6x4m");
        let has = |e: &Editor, line: &str| e.event.description.lines().any(|l| l == line);
        assert!(has(&e, "- 4m 93-95% Pace intensity=interval"));
        press(&mut e, "jh--l+");
        assert!(has(&e, "- 1m30s 1-61% Pace intensity=rest"));
        let mut e = editor("Easy 70m", "- 70m normal 70-76% Pace 71% HR");
        let before = e.event.metrics.load;
        press(&mut e, "-----");
        assert_eq!(e.event.name, "Easy 65m");
        assert_eq!(e.event.description, "- 65m normal 70-76% Pace 71% HR");
        assert!(e.event.metrics.load < before);
        press(&mut e, "+++++");
        assert!(e.event.same(&e.base), "back where it started");
    }

    #[test]
    fn values_and_names_can_be_typed() {
        let mut e = editor("Easy 45m", "- 45m 70-76% Pace");
        press(&mut e, "i<<<50\n");
        assert_eq!(e.event.name, "Easy 50m");
        assert_eq!(e.event.metrics.secs, 3_000.0);
        press(&mut e, "i<<<12mm\n");
        assert!(e.notice.as_ref().unwrap().contains("isn't a duration"));
        assert!(e.typing.is_some(), "stays open to correct it");
        press(&mut e, "\x1bli<<<<<<z2\n");
        assert_eq!(e.event.description, "- 50m z2 Pace");
        press(&mut e, "+i<<5:30\n");
        assert_eq!(e.event.description, "- 50m 5:30/km Pace");
        press(&mut e, "+");
        assert_eq!(e.event.description, "- 50m 5:25/km Pace");
        press(&mut e, "nX\nh+");
        assert_eq!(e.event.name, "Easy 50mX", "no size left to follow");
        press(&mut e, "-n<\n+");
        assert_eq!(e.event.name, "Easy 51m");
        let mut e = editor("Run", "- 45m 71% HR");
        press(&mut e, "l+");
        assert_eq!(e.notice.as_deref(), Some(no_pace().as_str()));
        press(&mut e, "i70-75\n");
        assert_eq!(e.event.description, "- 45m 70-75% Pace 71% HR");
    }

    #[test]
    fn blank_workout_title_tracks_the_entered_units_and_expanded_duration() {
        let mut e = editor(DEFAULT_NAME, STEADY);
        e.fresh = true;
        press(&mut e, "i<<<1mi\n");
        assert_eq!(e.event.name, "Easy 1mi");
        press(&mut e, "i<<<5m\nrv3r");
        assert_eq!(e.event.name, "Run 36m");
        press(&mut e, "f+");
        assert_eq!(e.event.name, "Run 42m");
        press(&mut e, "n<<<<<<<Hills\n+");
        assert_eq!(e.event.name, "Hills");
    }
    #[test]
    fn duration_edits_preserve_distance_units_and_small_steps() {
        let mut e = editor("Mile", "- 1mi 75% Pace");
        press(&mut e, "i\n");
        assert_eq!(e.event.description, "- 1mi 75% Pace");
        let area = Rect::new(0, 0, 80, 24);
        let mut buf = Buffer::empty(area);
        e.draw(&zones(), &mut buf, area);
        assert!(crate::ui::text(&buf, false).contains("1mi"));
        press(&mut e, "i<<<1.005km\n");
        assert_eq!(e.event.description, "- 1.005km 75% Pace");
        press(&mut e, "i<<<<<<<50mtr\n-");
        assert_eq!(e.event.description, "- 50mtr 75% Pace");
        e.draw(&zones(), &mut buf, area);
        assert!(crate::ui::text(&buf, false).contains("50 m"));
        let mut e = editor("Run", "* 3s 90% Pace\n* 10s 60% Pace");
        press(&mut e, "-vj3r");
        assert!(e.event.description.contains("3x\n* 3s"));
    }
    #[test]
    fn step_motion_expansion_and_deleted_registers_follow_the_cursor() {
        let mut e = editor("Run", "2x\n- 5m 95% Pace\n\n- 2m 60% Pace");
        press(&mut e, "k");
        assert_eq!(e.at, 2);
        press(&mut e, "j2j");
        assert_eq!(e.at, 2);
        press(&mut e, "ggv3rGf");
        assert_eq!(e.at, 6);
        press(&mut e, "ugg");
        assert_eq!(e.at, 0);
        let mut e = editor("Run", "2x\n- 5m 95% Pace\n\n- 2m 60% Pace");
        press(&mut e, "jddp");
        assert_eq!(e.script.blocks.len(), 2);
        assert_eq!(e.script.blocks[1].count(), 2);
    }
    #[test]
    fn repeat_limit_is_shared_by_typing_and_adjustments() {
        let mut low = editor("Recovery", "- 1m 10-11% Pace");
        press(&mut low, "l--");
        assert_eq!(low.event.description, "- 1m 10-10% Pace");
        let mut e = editor("Set", "99x\n- 1m 90% Pace");
        press(&mut e, "+");
        assert_eq!(e.script.blocks[0].count(), 99);
        press(&mut e, "i<<100\n");
        assert!(e.typing.is_some());
    }
    #[test]
    fn saved_groups_follow_server_ids_and_roundtrip_without_rewriting_text() {
        let mut e = editor(
            "Sets 2x1m",
            "2x\n- 1m 90% Pace\n- 30s 55% Pace\n\n- 2m 65% Pace",
        );
        let uid = uuid::Uuid::new_v4();
        e.event.key = crate::workout::PlanKey::New(uid);
        e.base.key = e.event.key;
        press(&mut e, "vG3r");
        let mut local = crate::local::Local::default();
        local.remember(&e.event, e.linked());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("links");
        local.save(&path).unwrap();
        let mut local = crate::local::Local::load(&path).unwrap();
        let mut sent = e.event.clone();
        sent.key = crate::workout::PlanKey::Sent(91);
        sent.uid = Some(uid);
        let mut reopened = Editor::new(sent.clone(), e.from, false).unwrap();
        reopened.relink(local.linked(&sent).unwrap());
        assert_eq!(reopened.group, e.group);
        press(&mut reopened, "j");
        assert!(reopened.event.same(&sent));
        press(&mut reopened, "k]+");
        assert_eq!(reopened.event.name, "Sets 4x 3x1m");
        assert_eq!(reopened.event.description.matches("3x").count(), 4);
        local.remember(&reopened.event, reopened.linked());
        assert!(local.linked(&sent).is_some());
        let mut changed = sent.clone();
        changed.description = changed.description.replace("90%", "95%");
        assert!(local.linked(&changed).is_none());
        let mut other = Editor::new(changed, e.from, false).unwrap();
        other.relink(local.linked(&sent).unwrap());
        assert!(other.group.is_none());
        press(&mut reopened, "f");
        local.remember(&reopened.event, reopened.linked());
        assert!(local.linked(&reopened.event).is_none());
    }
    #[test]
    fn nested_sets_link_edits_until_expanded() {
        let mut e = editor(
            "Sets 2x1m",
            "2x\n- 1m 90% Pace\n- 30s 55% Pace\n\n- 2m 65% Pace",
        );
        press(&mut e, "vG3r");
        assert_eq!(e.event.name, "Sets 3x 2x1m");
        assert_eq!(e.event.metrics.secs, 900.);
        assert_eq!(e.event.description.matches("2x").count(), 3);
        assert_eq!(Script::parse(&e.event.description).problem(""), None);
        press(&mut e, "[+");
        assert_eq!(e.event.metrics.secs, 780.);
        assert_eq!(e.event.description.matches("3x").count(), 2);
        press(&mut e, "f");
        assert!(e.group.is_none());
        assert_eq!(e.rows().len(), 8);
        press(&mut e, "u");
        assert!(e.group.is_some());
        press(&mut e, "uuu");
        assert!(e.group.is_none());
        press(&mut e, "ggjv3r");
        assert_eq!(e.event.metrics.secs, 540.);
        assert_eq!(e.event.description.matches("- 1m").count(), 3);
        let area = Rect::new(0, 0, 80, 24);
        let mut buf = Buffer::empty(area);
        e.draw(&zones(), &mut buf, area);
        assert!(crate::ui::text(&buf, false).contains("3x"));
        let mut e = editor("Limits", "99x\n- 1m 90% Pace\n- 1m 70% Pace");
        press(&mut e, "v99r");
        assert!(e.group.is_none() && e.notice.is_some());
    }
    #[test]
    fn blocks_and_numeric_edits() {
        let mut e = editor("Easy", STEADY);
        press(&mut e, "3+.");
        assert_eq!(e.event.metrics.secs, 2160.);
        press(&mut e, "a-vk4r");
        assert_eq!(e.script.blocks[0].count(), 4);
        assert_eq!(e.rows().len(), 3);
        press(&mut e, "yp");
        assert_eq!(e.rows().len(), 6);
        press(&mut e, "K");
        assert_eq!(e.at, 0);
        press(&mut e, "jJ");
        assert!(e.event.description.starts_with("\n4x\n- 35m"));
        press(&mut e, "Ggg");
        assert_eq!(e.at, 0);
        press(&mut e, "O");
        assert_eq!(e.rows().len(), 7);
        press(&mut e, "vjd");
        assert_eq!(e.rows().len(), 7);
    }
    #[test]
    fn deleting_all_children_removes_repeat_heading() {
        let mut e = editor("Sub-T 2x12m", SUB_T);
        press(&mut e, "jvjd");
        assert!(!e.event.description.contains("2x"));
        assert_eq!(e.rows().len(), 2);
        press(&mut e, "u");
        assert_eq!(e.event.description, SUB_T);
    }
    #[test]
    fn inline_append_insert_change_and_unwrap() {
        let mut e = editor("Easy", STEADY);
        press(&mut e, "C5m\nI1\nA30s\n");
        assert!(
            e.event.description.contains("15m30s"),
            "{}",
            e.event.description
        );
        press(&mut e, "rd");
        assert!(!e.event.description.contains("2x"));
        assert!(e.event.description.contains("15m30s"));
        press(&mut e, "u");
        assert!(e.event.description.contains("2x"));
        press(&mut e, "r");
        assert!(!e.event.description.contains("2x"));
    }
    #[test]
    fn steps_come_go_and_repeat() {
        let mut e = editor("Easy 30m", STEADY);
        press(&mut e, "d");
        assert!(e.notice.as_ref().unwrap().contains("last step stays"));
        press(&mut e, "r");
        let repeat = format!("2x\n{STEADY}\n{REST}");
        assert_eq!(e.event.description, repeat);
        press(&mut e, "ja");
        assert_eq!(e.rows().len(), 4);
        press(&mut e, "d");
        assert_eq!(e.event.description, repeat);

        let mut e = editor("Sub-T 2x12m", SUB_T);
        press(&mut e, "ka");
        let between = format!("=warmup\n\n{STEADY}\n\n2x");
        assert!(e.event.description.contains(&between));
        assert_eq!(e.row(), Row::Step(1, 0));
        press(&mut e, "djjja");
        let between = format!("=rest\n\n{STEADY}\n\nCooldown");
        assert!(e.event.description.contains(&between));
        press(&mut e, "d");
        assert!(e.event.same(&e.base));
        press(&mut e, "kkkd");
        assert!(!e.event.description.contains("2x") && e.rows().len() == 2);
    }
}
