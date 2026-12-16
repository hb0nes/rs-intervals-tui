//! The `:` line: vim's commands, and every operation by name.

use crate::adjust::Adjustment;
use crate::keys;
use nucleo_matcher::{
    Config, Matcher, Utf32Str,
    pattern::{CaseMatching, Normalization, Pattern},
};
use ratatui::{
    buffer::Buffer,
    crossterm::event::{KeyCode, KeyEvent},
    layout::Rect,
    style::Style,
    text::{Line, Span},
    widgets::{Paragraph, Widget},
};
use tui_input::Input;

use crate::keys::labels::*;
use crate::{
    planner::{field, type_into},
    sheet,
    ui::{MUTED, ORANGE, TINT},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    New,
    Blank,
    Manage,
    Yank,
    Paste,
    Steps,
    Text,
    Rename,
    Scale,
    Progress,
    Adjust(Adjustment),
    Compare,
    Build,
    Swap,
    CopyTo,
    Move,
    Delete,
    Save,
    Review,
    Send,
    SendQuit,
    Revert,
    Quit,
    QuitNow,
}

/// Where an operation means something.
#[derive(Clone, Copy, PartialEq)]
enum Needs {
    Nothing,
    /// The overview or the Days panel.
    Plan,
    /// The Days panel, where the cursor is on one workout.
    Workout,
}

struct Operation {
    name: &'static str,
    keys: &'static str,
    needs: Needs,
    action: Action,
}

const fn op(name: &'static str, keys: &'static str, needs: Needs, action: Action) -> Operation {
    Operation {
        name,
        keys,
        needs,
        action,
    }
}

const OPERATIONS: [Operation; 26] = [
    op("new workout", "o", Needs::Plan, Action::New),
    op("blank workout", "O", Needs::Plan, Action::Blank),
    op("manage workout library", "b", Needs::Plan, Action::Manage),
    op("yank", "y", Needs::Plan, Action::Yank),
    op("paste alongside", "p P", Needs::Plan, Action::Paste),
    op("edit as text", "e E", Needs::Plan, Action::Text),
    op("edit steps", "s", Needs::Plan, Action::Steps),
    op("rename", "n", Needs::Workout, Action::Rename),
    op("scale", "< >", Needs::Plan, Action::Scale),
    op(
        "warmup 10m",
        ":warmup",
        Needs::Plan,
        Action::Adjust(Adjustment::Warmup(600)),
    ),
    op(
        "cooldown 8m",
        ":cooldown",
        Needs::Plan,
        Action::Adjust(Adjustment::Cooldown(480)),
    ),
    op(
        "reps -1",
        ":reps",
        Needs::Plan,
        Action::Adjust(Adjustment::Reps(-1)),
    ),
    op("progress", "", Needs::Plan, Action::Progress),
    op(
        "build training block",
        "B :block",
        Needs::Plan,
        Action::Build,
    ),
    op("compare weeks", "c :compare", Needs::Plan, Action::Compare),
    op("swap with week", "", Needs::Plan, Action::Swap),
    op("copy to week", ":cpwk", Needs::Plan, Action::CopyTo),
    op("move", "m", Needs::Plan, Action::Move),
    op("delete", "d", Needs::Plan, Action::Delete),
    op("save to library", "S", Needs::Workout, Action::Save),
    op("send to Intervals.icu", ":w", Needs::Nothing, Action::Send),
    op("review draft", "W :review", Needs::Nothing, Action::Review),
    op("send and quit", ":wq :x", Needs::Nothing, Action::SendQuit),
    op(
        "revert an earlier send",
        ":revert",
        Needs::Nothing,
        Action::Revert,
    ),
    op("quit", ":q", Needs::Nothing, Action::Quit),
    op(
        "quit without sending",
        ":q!",
        Needs::Nothing,
        Action::QuitNow,
    ),
];

impl Action {
    pub fn shortcuts(self) -> &'static str {
        OPERATIONS.iter().find(|op| op.action == self).unwrap().keys
    }
    pub fn command(self) -> &'static str {
        self.shortcuts()
            .split_whitespace()
            .find(|k| k.starts_with(':'))
            .unwrap_or("")
    }
    pub fn key(self) -> &'static str {
        self.shortcuts()
            .split_whitespace()
            .find(|k| k.len() == 1)
            .unwrap_or("")
    }
    pub fn scale_delta(key: KeyCode) -> Option<i8> {
        let KeyCode::Char(c) = key else { return None };
        Self::Scale
            .shortcuts()
            .split_whitespace()
            .zip([-10, 10])
            .find_map(|(k, by)| k.starts_with(c).then_some(by))
    }
}

/// Which of the names match what was typed, best first.
pub fn find(text: &str, names: impl Iterator<Item = String>) -> Vec<usize> {
    let pattern = Pattern::parse(text.trim(), CaseMatching::Ignore, Normalization::Smart);
    let mut matcher = Matcher::new(Config::DEFAULT);
    let mut chars = Vec::new();
    let score = |(i, name): (usize, String)| {
        let score = pattern.score(Utf32Str::new(&name, &mut chars), &mut matcher)?;
        Some((std::cmp::Reverse(score), i))
    };
    let mut found: Vec<_> = names.enumerate().filter_map(score).collect();
    found.sort_unstable();
    found.into_iter().map(|(_, i)| i).collect()
}

/// Where a key moves the cursor in a list of `n`, around its ends. `None` for other keys.
pub fn moved(key: KeyEvent, at: Option<usize>, n: usize) -> Option<usize> {
    let down = match key.code {
        keys::PICK_DOWN | keys::NEXT => true,
        keys::PICK_UP | keys::PREV => false,
        _ if PICK_N.matches(key) || PICK_J.matches(key) => true,
        _ if PICK_P.matches(key) || PICK_K.matches(key) => false,
        _ => return None,
    };
    let last = n.saturating_sub(1);
    Some(match at {
        Some(at) if down && at < last => at + 1,
        Some(at) if !down && at > 0 => at - 1,
        _ if down => 0,
        _ => last,
    })
}

pub struct Palette {
    input: Input,
    /// Which of the matches is picked, once one is.
    at: Option<usize>,
    list: Vec<&'static Operation>,
}

pub enum Pressed {
    Stay,
    Close,
    Run(Action),
    Unknown(String),
}

impl Palette {
    /// `days` is for a cursor on one workout, `plan` for one on a week or a workout.
    pub fn new(days: bool, plan: bool) -> Self {
        let fits = |o: &&'static Operation| match o.needs {
            Needs::Nothing => true,
            Needs::Plan => plan,
            Needs::Workout => days,
        };
        Self {
            input: Input::default(),
            at: None,
            list: OPERATIONS.iter().filter(fits).collect(),
        }
    }

    pub fn binding(days: bool, plan: bool, c: char) -> Option<Action> {
        Self::new(days, plan)
            .list
            .iter()
            .find(|o| {
                o.keys
                    .split_whitespace()
                    .any(|k| k.len() == 1 && k.starts_with(c))
            })
            .map(|o| o.action)
    }
    pub fn adjustments() -> Self {
        let mut p = Self::new(false, true);
        p.list.retain(|op| matches!(op.action, Action::Adjust(_)));
        p
    }
    fn adjustment(&self) -> Option<Result<Adjustment, &'static str>> {
        let (cmd, value) = self.input.value().trim().split_once(char::is_whitespace)?;
        self.list.iter().find(|o| {
            matches!(o.action, Action::Adjust(_)) && o.keys.strip_prefix(':') == Some(cmd)
        })?;
        Some(Adjustment::parse(cmd, value.trim()))
    }
    fn matches(&self) -> Vec<&'static Operation> {
        let text = self.input.value().trim();
        let text = if self.adjustment().is_some() {
            text.split_whitespace().next().unwrap()
        } else {
            text
        };
        let exact = self
            .list
            .iter()
            .find(|op| {
                op.keys
                    .split_whitespace()
                    .any(|k| k.strip_prefix(':') == Some(text))
            })
            .map(|o| o.action);
        if let Some(action) = exact {
            return self
                .list
                .iter()
                .copied()
                .filter(|o| o.action == action)
                .collect();
        }
        let names = self.list.iter().map(|o| o.name.to_string());
        let found = find(self.input.value(), names);
        found
            .into_iter()
            .map(|i| self.list[i])
            .filter(|op| op.action != Action::QuitNow)
            .collect()
    }

    pub fn press(&mut self, key: KeyEvent) -> Pressed {
        let matches = self.matches();
        if let Some(at) = moved(key, self.at, matches.len()) {
            self.at = (!matches.is_empty()).then_some(at);
            return Pressed::Stay;
        }
        match key.code {
            keys::BACK => return Pressed::Close,
            _ if STOP.matches(key) => return Pressed::Close,
            KeyCode::Backspace if self.input.value().is_empty() => return Pressed::Close,
            keys::OPEN => return self.enter(&matches),
            _ => {
                type_into(&mut self.input, key);
                let some = !self.input.value().trim().is_empty() && !self.matches().is_empty();
                self.at = some.then_some(0);
            }
        }
        Pressed::Stay
    }

    fn enter(&self, matches: &[&'static Operation]) -> Pressed {
        let text = self.input.value().trim();
        if let Some(result) = self.adjustment() {
            return result.map_or(Pressed::Stay, |adjustment| {
                Pressed::Run(Action::Adjust(adjustment))
            });
        }
        match self.at.and_then(|at| matches.get(at)) {
            Some(operation) => Pressed::Run(operation.action),
            None if text.is_empty() => Pressed::Close,
            None => Pressed::Unknown(text.into()),
        }
    }

    pub fn draw(&self, buf: &mut Buffer, area: Rect) {
        let keys = format!("{PICK_UP}/{PICK_DOWN} pick · {OPEN} run · {BACK} back");
        let matches = self.matches();
        let height = self.list.len() as u16 + 4;
        let inner = sheet::frame(buf, area, ("Command", &keys), height);
        let line = |y: u16| Rect::new(inner.x + 1, y, inner.width.saturating_sub(2), 1);
        if inner.height == 0 {
            return;
        }
        let mut input = vec![Span::styled(":", Style::new().fg(ORANGE).bold())];
        input.extend(field(&self.input));
        Paragraph::new(Line::from(input)).render(line(inner.y), buf);
        if let Some(value) = self.adjustment()
            && inner.height > 1
        {
            let msg = match value {
                Ok(_) => "Enter to preview matching steps",
                Err(err) => err,
            };
            Paragraph::new(Line::styled(msg, ORANGE)).render(line(inner.y + 1), buf);
        }
        let room = usize::from(inner.height.saturating_sub(2));
        let top = (self.at.unwrap_or(0) + 1).saturating_sub(room);
        for (i, operation) in matches.iter().enumerate().skip(top).take(room) {
            let place = line(inner.y + 2 + (i - top) as u16);
            Paragraph::new(operation.name).render(place, buf);
            let keys = Line::styled(operation.keys, MUTED).right_aligned();
            Paragraph::new(keys).render(place, buf);
            if self.at == Some(i) {
                let whole = Rect::new(inner.x, place.y, inner.width, 1);
                buf.set_style(whole, Style::new().bg(TINT).bold());
            }
        }
        if matches.is_empty() && room > 0 {
            let none = Line::styled("Nothing by that name", MUTED);
            Paragraph::new(none).render(line(inner.y + 2), buf);
        }
    }
}

#[derive(Default)]
pub struct Help {
    filter: Input,
    at: usize,
}
impl Help {
    fn entries(&self) -> Vec<(String, String)> {
        let mut entries: Vec<_> = OPERATIONS
            .iter()
            .map(|o| {
                let panel = match o.needs {
                    Needs::Workout => "Days",
                    Needs::Plan => "Plan",
                    Needs::Nothing => "Command",
                };
                let key = if o.keys.is_empty() {
                    format!(":{}", o.name)
                } else {
                    o.keys.into()
                };
                (format!("{panel} · {}", o.name), key)
            })
            .collect();
        entries.extend(crate::keys::entries());
        find(
            self.filter.value(),
            entries.iter().map(|(a, b)| format!("{a} {b}")),
        )
        .into_iter()
        .map(|i| entries[i].clone())
        .collect()
    }
    pub fn press(&mut self, key: KeyEvent) -> bool {
        if matches!(key.code, keys::BACK | keys::OPEN | keys::HELP) {
            return false;
        }
        if let Some(at) = moved(key, Some(self.at), self.entries().len()) {
            self.at = at
        } else {
            type_into(&mut self.filter, key);
            self.at = 0
        }
        true
    }
    pub fn draw(&self, buf: &mut Buffer, area: Rect) {
        let mut rows: Vec<_> = self
            .entries()
            .into_iter()
            .map(|(name, key)| sheet::Row::new(name).right(Line::styled(key, ORANGE)))
            .collect();
        if rows.is_empty() {
            rows.push(sheet::Row::new("No matching shortcuts"))
        }
        let title = format!("Help · {HELP} {}_", self.filter.value());
        sheet::draw(
            buf,
            area,
            (
                &title,
                &format!("Type to filter · {PICK_UP}/{PICK_DOWN} scroll · {BACK} back"),
            ),
            &rows,
            self.at,
            true,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::crossterm::event::KeyModifiers;

    #[test]
    fn advertised_commands_dispatch_in_the_right_panels() {
        let mut seen = std::collections::BTreeSet::new();
        for op in OPERATIONS {
            for shortcut in op.keys.split_whitespace() {
                assert!(seen.insert(shortcut));
                if let Some(cmd) = shortcut.strip_prefix(':') {
                    assert_eq!(run(true, true, &format!("{cmd}\n")), Ok(op.action));
                } else {
                    assert_eq!(shortcut.chars().count(), 1);
                    for (days, plan) in [(true, true), (false, true), (false, false)] {
                        let available = match op.needs {
                            Needs::Workout => days,
                            Needs::Plan => plan,
                            Needs::Nothing => true,
                        };
                        assert_eq!(
                            Palette::binding(days, plan, shortcut.chars().next().unwrap()),
                            available.then_some(op.action)
                        );
                    }
                }
            }
        }
        let entries = Help::default().entries();
        for key in ["gg/G", "Ctrl-J", "Ctrl-F", "Ctrl-R", "Shift-Tab", "PgDn"] {
            assert!(entries.iter().any(|(_, keys)| keys.contains(key)), "{key}");
        }
    }

    fn run(days: bool, plan: bool, keys: &str) -> Result<Action, String> {
        let mut palette = Palette::new(days, plan);
        for c in keys.chars() {
            let code = match c {
                '\n' => KeyCode::Enter,
                '\t' => KeyCode::Down,
                c => KeyCode::Char(c),
            };
            match palette.press(KeyEvent::new(code, KeyModifiers::NONE)) {
                Pressed::Run(action) => return Ok(action),
                Pressed::Unknown(text) => return Err(text),
                Pressed::Close => return Err("closed".into()),
                Pressed::Stay => {}
            }
        }
        Err("still open".into())
    }

    #[test]
    fn commands_win_over_names_and_names_match_loosely() {
        for (keys, action) in [
            ("w\n", Action::Send),
            ("q\n", Action::Quit),
            ("q!\n", Action::QuitNow),
            ("wq\n", Action::SendQuit),
            ("x\n", Action::SendQuit),
            ("sc\n", Action::Scale),
            ("swap\n", Action::Swap),
            ("cpwk\n", Action::CopyTo),
            ("revert\n", Action::Revert),
            ("text\n", Action::Text),
            ("lib\n", Action::Manage),
            ("save\n", Action::Save),
            ("\t\t\n", Action::Blank),
        ] {
            assert_eq!(run(true, true, keys), Ok(action), "{keys}");
        }
        assert_eq!(run(true, true, "\n"), Err("closed".into()));
        assert!(run(true, true, "qw\n").is_err());
        assert_eq!(run(true, true, "zzz\n"), Err("zzz".into()));
        assert_eq!(run(false, true, "rename\n"), Err("rename".into()));
        assert_eq!(run(false, false, "\t\n"), Ok(Action::Send));
    }
}
