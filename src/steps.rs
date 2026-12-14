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

use crate::{
    data::{Target, Zones},
    days::{clock, profile},
    detail,
    draft::At,
    planner::{field, letter, type_into},
    script::{Block, Piece, Role, Script, Size, show_size, show_target, size, target},
    sheet,
    ui::{ACCENT, MUTED, ORANGE, PLAN, TINT},
    workout::PlanEvent,
};

/// What a new workout and a new step start as.
pub const STEADY: &str = "- 30m 70-76% Pace";
const REST: &str = "- 1m 1-60% Pace intensity=rest";
const NO_PACE: &str = "No pace to adjust · i types one · E edits the text";

/// A workout being edited. Every change goes into its text, so what the table doesn't show
/// stays as it is.
pub struct Editor {
    /// As opened, and as the edits leave it.
    base: PlanEvent,
    pub event: PlanEvent,
    /// Where the cursor was when it opened.
    pub from: At,
    /// Not a workout yet, so there is nothing to compare with.
    fresh: bool,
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
            base: event.clone(),
            origin: (event.name.clone(), script.clone()),
            event,
            from,
            fresh,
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

    /// Goes on with the workout as it was edited as text meanwhile.
    pub fn resume(self, event: PlanEvent) -> Option<Self> {
        let base = self.base;
        Self::new(event, self.from, self.fresh).map(|editor| Self { base, ..editor })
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

    pub fn press(&mut self, key: KeyEvent, zones: &Zones) -> Pressed {
        self.notice = None;
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        let stop = control && key.code == KeyCode::Char('c');
        if let Some((what, input)) = &mut self.typing {
            match key.code {
                KeyCode::Esc => self.typing = None,
                _ if stop => self.typing = None,
                KeyCode::Enter => {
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
        match letter(key.code) {
            _ if stop => return Pressed::Drop,
            _ if control => {}
            KeyCode::Esc | KeyCode::Char('q') => return Pressed::Drop,
            KeyCode::Enter => return Pressed::Keep,
            KeyCode::Char('E') => return Pressed::Text,
            KeyCode::Char('j') => self.at += 1,
            KeyCode::Char('k') => self.at = self.at.saturating_sub(1),
            KeyCode::Char('h') => self.pace = false,
            KeyCode::Char('l') => self.pace = true,
            KeyCode::Char('+' | '=') => self.adjust(1),
            KeyCode::Char('-' | '_') => self.adjust(-1),
            KeyCode::Char('i') => self.typing = Some((Typing::Value, self.value().into())),
            KeyCode::Char('n') => {
                self.typing = Some((Typing::Name, self.event.name.clone().into()));
            }
            KeyCode::Char('a') => self.add(),
            KeyCode::Char('r') => self.repeat(),
            KeyCode::Char('d') => self.delete(),
            _ => {}
        }
        self.update(zones);
        Pressed::Stay
    }

    /// Takes the text's numbers over into the workout, and the name along with them.
    fn update(&mut self, zones: &Zones) {
        self.at = self.at.min(self.rows().len() - 1);
        let text = self.script.text();
        let event = if text == self.base.description {
            self.base.clone()
        } else {
            self.base.with_text(text, zones)
        };
        self.event = PlanEvent {
            name: follow(&self.origin.0, &self.origin.1, &self.script),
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

    fn adjust(&mut self, by: i32) {
        match self.row() {
            Row::Reps(b) => {
                let n = self.script.blocks[b].count().saturating_add_signed(by);
                self.script.put_count(b, n.max(1));
            }
            Row::Step(b, s) => {
                let piece = self.piece(b, s).clone();
                if !self.pace {
                    let size = resized(piece.size, piece.role, by);
                    self.script.put_size(&piece, size);
                } else if let Some(pace) = piece.pace() {
                    let pace = show_target(&shifted(pace, f64::from(by)));
                    self.script.put_pace(&piece, &pace);
                } else {
                    self.notice = Some(NO_PACE.into());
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
            Row::Reps(b) => match text.trim_end_matches('x').parse::<u32>() {
                Ok(n) if (1..=99).contains(&n) => {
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
                if let Some(size) = size(text).or_else(|| size(&format!("{text}m"))) {
                    self.script.put_size(&piece, size);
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

    /// Makes the step a repeat of itself with a rest.
    fn repeat(&mut self) {
        let (Row::Reps(b) | Row::Step(b, _)) = self.row();
        let block = &self.script.blocks[b];
        if block.reps.is_some() {
            self.notice = Some("This repeats already".into());
        } else if let [piece] = &block.steps[..]
            && piece.role == Role::Steady
        {
            let line = piece.line;
            self.script.insert(line + 1, &[REST]);
            self.script.insert(line, &["2x"]);
        } else {
            self.notice = Some("Only a step on its own can repeat · E edits the text".into());
        }
    }

    fn delete(&mut self) {
        match self.row() {
            Row::Step(b, s) if self.script.blocks[b].steps.len() > 1 => {
                let line = self.piece(b, s).line;
                self.script.remove(line..line + 1);
            }
            Row::Reps(b) | Row::Step(b, _) if self.script.blocks.len() > 1 => {
                self.script.remove_block(b);
            }
            _ => {
                let text = "The last step stays · Esc, then d deletes the workout";
                self.notice = Some(text.into());
            }
        }
    }

    /// What the keys do, or what is being typed.
    pub fn footer(&self) -> Vec<Span<'static>> {
        let bold = Style::new().fg(ORANGE).bold();
        if let Some((what, input)) = &self.typing {
            let label = match what {
                Typing::Name => " Name  ",
                Typing::Value => " Value  ",
            };
            let mut spans = vec![Span::styled(label, bold)];
            spans.extend(field(input));
            let hint = self.notice.as_deref().unwrap_or("Enter set · Esc back");
            spans.push(Span::styled(format!("  {hint}"), MUTED));
            return spans;
        }
        match &self.notice {
            Some(notice) => vec![Span::styled(format!(" {notice}"), bold)],
            None => vec![
                Span::styled(" Steps ", bold),
                Span::raw(
                    " j/k step · h/l duration/pace · +/- adjust · i type · a add · r repeat · d delete · n name · E as text · Enter keep · Esc drop",
                ),
            ],
        }
    }

    pub fn draw(&self, zones: &Zones, buf: &mut Buffer, area: Rect) {
        let steps = zones.measure(&self.script.steps()).steps;
        let rows = self.rows();
        let day = self.event.start.format("%a %m-%d");
        let title = format!("{day} · {}", self.event.name);
        let keys = "Enter keep · Esc drop";
        let inner = sheet::frame(buf, area, (&title, keys), rows.len() as u16 + 7);
        let line = |y: u16| Rect::new(inner.x + 1, y, inner.width.saturating_sub(2), 1);
        let bars = Rect {
            height: inner.height.min(2),
            ..line(inner.y)
        };
        profile(buf, bars, &self.event.metrics.profile);
        let room = usize::from(inner.height.saturating_sub(5));
        let top = (self.at + 1).saturating_sub(room);
        for (i, (row, step)) in rows.iter().zip(&steps).enumerate().skip(top).take(room) {
            let y = inner.y + 3 + (i - top) as u16;
            let mut text = detail::step_line(step, zones);
            let mut lit = 0;
            if let Row::Step(b, s) = *row {
                let piece = self.piece(b, s);
                if piece.pace().is_none() {
                    let rest = self.script.lines[piece.line][piece.size_at.end..].trim();
                    let rest = if rest.is_empty() { "–" } else { rest };
                    text.spans[2] = Span::styled(format!(" {rest} "), MUTED);
                }
                lit = 1 + usize::from(self.pace);
            }
            let indent = 2 * u16::from(step.depth);
            let place = line(y);
            let place = Rect {
                x: place.x + indent,
                width: place.width.saturating_sub(indent),
                ..place
            };
            if i == self.at {
                light(&mut text, lit);
                let whole = Rect::new(inner.x, y, inner.width, 1);
                buf.set_style(whole, Style::new().bg(TINT));
            }
            Paragraph::new(text).render(place, buf);
        }
        if inner.height > 3 {
            Paragraph::new(self.totals()).render(line(inner.bottom() - 1), buf);
        }
    }

    /// Time, distance and load, with what they were.
    fn totals(&self) -> Line<'static> {
        let (old, new) = (&self.base.metrics, &self.event.metrics);
        let km = |meters: f64| format!("{:.1} km", meters / 1_000.0);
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
            Size::Secs(secs.saturating_add_signed(by * step).max(5))
        }
        Size::Meters(meters) => {
            let small = meters < 1_000.0 || (meters == 1_000.0 && by < 0);
            let step = if small { 100.0 } else { 500.0 };
            Size::Meters((meters + f64::from(by) * step).max(100.0))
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

/// The name with the sizes in it as the steps have them now: "Sub-T 2x12m" follows its repeat,
/// "Easy 45m" its step or its whole length. Sizes that never matched stay.
pub fn follow(name: &str, old: &Script, new: &Script) -> String {
    let mut name = name.to_string();
    let (a, b) = (repeats(old), repeats(new));
    if a.len() == b.len() {
        for ((n, size), (n2, size2)) in a.into_iter().zip(b) {
            STYLES.iter().any(|style| {
                let sizes = style(size).zip(style(size2).or_else(|| STYLES[0](size2)));
                sizes.is_some_and(|(old, new)| {
                    swap(&mut name, &format!("{n}x{old}"), &format!("{n2}x{new}"))
                })
            });
        }
    }
    let (a, b) = (steady(old), steady(new));
    let mut sizes: Vec<(Size, Size)> = Vec::new();
    if a.len() == b.len() {
        sizes.extend(a.into_iter().zip(b));
    }
    sizes.extend(total(old).zip(total(new)));
    for (a, b) in sizes {
        // Without a count, a number alone says too little to be taken for minutes.
        let found = STYLES[..4].iter().any(|style| {
            let sizes = style(a).zip(style(b).or_else(|| STYLES[0](b)));
            sizes.is_some_and(|(old, new)| swap(&mut name, &old, &new))
        });
        if found {
            break;
        }
    }
    name
}

/// Count and work size of every repeat.
fn repeats(script: &Script) -> Vec<(u32, Size)> {
    let work = |block: &Block| {
        let step = block.steps.iter().find(|p| p.role == Role::Work)?;
        Some((block.count(), step.size))
    };
    let blocks = script.blocks.iter().filter(|b| b.reps.is_some());
    blocks.filter_map(work).collect()
}

fn steady(script: &Script) -> Vec<Size> {
    let steps = script.blocks.iter().flat_map(|b| &b.steps);
    let steady = steps.filter(|p| p.role == Role::Steady);
    steady.map(|p| p.size).collect()
}

fn total(script: &Script) -> Option<Size> {
    let mut secs = 0;
    for block in &script.blocks {
        for step in &block.steps {
            match step.size {
                Size::Secs(n) => secs += block.count() * n,
                Size::Meters(_) => return None,
            }
        }
    }
    Some(Size::Secs(secs))
}

/// Ways a size is written in names: `70m`, `1h10m`, `70min`, `70'`, and `70` after a count.
const STYLES: [fn(Size) -> Option<String>; 5] = [
    |size| Some(minutes(size).map_or_else(|| show_size(size), |m| format!("{m}m"))),
    |size| Some(show_size(size)),
    |size| minutes(size).map(|m| format!("{m}min")),
    |size| minutes(size).map(|m| format!("{m}'")),
    |size| minutes(size).map(|m| m.to_string()),
];

fn minutes(size: Size) -> Option<u32> {
    match size {
        Size::Secs(secs) if secs % 60 == 0 => Some(secs / 60),
        _ => None,
    }
}

/// Replaces `old` where it stands as a word of its own. Returns whether it did.
fn swap(name: &mut String, old: &str, new: &str) -> bool {
    let part = |c: char| c.is_alphanumeric() || c == '.';
    let found = name.match_indices(old).map(|(at, _)| at).find(|&at| {
        let before = name[..at].chars().next_back();
        let after = name[at + old.len()..].chars().next();
        !before.is_some_and(part) && !after.is_some_and(part)
    });
    if let Some(at) = found {
        name.replace_range(at..at + old.len(), new);
    }
    found.is_some()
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
        assert_eq!(e.notice.as_deref(), Some(NO_PACE));
        press(&mut e, "i70-75\n");
        assert_eq!(e.event.description, "- 45m 70-75% Pace 71% HR");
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

    #[test]
    fn names_follow_only_what_they_matched() {
        let strides = |m, n| format!("- {m}m 70% Pace\n\n{n}x\n- 20s 110% Pace\n- 40s 50% Pace");
        let sub = |n, m| format!("{n}x\n- {m}m 95% Pace\n- 1m 60% Pace");
        let steady = |m| format!("- {m}m 70% Pace");
        let two = |m| format!("- 40m 70% Pace\n- {m}m 80% Pace");
        let cases = [
            ("Sub-T 2x12", sub(2, 12), sub(3, 10), "Sub-T 3x10"),
            ("5 x race", sub(2, 12), sub(3, 10), "5 x race"),
            ("Long 1h30m", steady(90), steady(80), "Long 1h20m"),
            (
                "Easy 40m + 6x20s",
                strides(40, 6),
                strides(35, 4),
                "Easy 35m + 4x20s",
            ),
            ("Run 145m", steady(45), steady(50), "Run 145m"),
            ("Build 60min", two(20), two(25), "Build 65min"),
        ];
        for (name, old, new, want) in cases {
            let (old, new) = (Script::parse(&old), Script::parse(&new));
            assert_eq!(follow(name, &old, &new), want);
        }
    }
}
