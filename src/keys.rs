//! Shared shortcuts for dispatch, footer hints and searchable help.
//! Calendar commands live in palette::OPERATIONS alongside their names.
use KeyCode::{BackTab, Char, Enter, Esc, Tab};
use ratatui::crossterm::event::KeyCode;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scope {
    Navigation,
    Dashboard,
    Display,
    Plan,
    Step,
    Set,
    Run,
    Match,
    Review,
    Picker,
    Quit,
    Recovery,
    Scale,
    Progress,
    Text,
    Library,
    Week,
    Move,
    Batch,
}
use Scope::*;
struct Binding {
    scope: Scope,
    codes: &'static [Shortcut],
    description: &'static str,
    hint: &'static str,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Shortcut(KeyCode, bool);
impl Shortcut {
    pub fn matches(self, key: ratatui::crossterm::event::KeyEvent) -> bool {
        use ratatui::crossterm::event::KeyModifiers;
        self.0 == key.code
            && self.1 == key.modifiers.contains(KeyModifiers::CONTROL)
            && !key
                .modifiers
                .intersects(KeyModifiers::ALT | KeyModifiers::SUPER | KeyModifiers::META)
    }
}
impl std::fmt::Display for Shortcut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Char(c) if self.1 => write!(f, "Ctrl-{}", c.to_ascii_uppercase()),
            Char(' ') => f.write_str("Space"),
            Char(c) => write!(f, "{c}"),
            BackTab => f.write_str("Shift-Tab"),
            KeyCode::PageUp => f.write_str("PgUp"),
            KeyCode::PageDown => f.write_str("PgDn"),
            KeyCode::Up => f.write_str("↑"),
            KeyCode::Down => f.write_str("↓"),
            k => write!(f, "{k:?}"),
        }
    }
}

pub const H: char = 'h';
pub const J: char = 'j';
pub const K: char = 'k';
pub const L: char = 'l';
pub const WEEK_BACK: char = '[';
pub const WEEK_AHEAD: char = ']';
pub const SHIFT_H: char = 'H';
pub const SHIFT_L: char = 'L';

macro_rules! shortcuts {
    ($($scope:ident [$($key:ident = $code:expr),+] $description:literal $hint:literal $($modifier:ident)?;)*) => {
        $($(pub const $key: KeyCode = $code;)+)*
        pub mod labels {
            $(shortcuts!(@labels [$($key),+] shortcuts!(@control $($modifier)?));)*
        }
        const ALL: &[Binding] = &[
            $(Binding {
                scope: $scope,
                codes: &[$(labels::$key),+],
                description: $description,
                hint: $hint,
            },)*
        ];
    };
    (@labels [$($key:ident),+] $ctrl:expr) => {
        $(pub const $key:super::Shortcut = super::Shortcut(super::$key,$ctrl);)+
    };
    (@control Ctrl) => { true };
    (@control) => { false };
}

shortcuts! {
    Navigation [LEFT = Char(H), ROW_DOWN = Char(J), ROW_UP = Char(K), RIGHT = Char(L)] "move (or arrow keys)" "";
    Navigation [PANEL_LEFT = Char(SHIFT_H), PANEL_DOWN = Char('J'), PANEL_UP = Char('K'), PANEL_RIGHT = Char(SHIFT_L)] "switch panels (Shift + hjkl)" "";
    Navigation [PREVIOUS_WEEK = Char(WEEK_BACK), NEXT_WEEK = Char(WEEK_AHEAD)] "change week" "";
    Move [EARLIER = Char(SHIFT_H), LATER = Char(SHIFT_L)] "carry a week earlier / later" "";
    Navigation [NEXT = Tab, PREV = BackTab] "switch panels" "";
    Navigation [STOP = Char('c')] "cancel or quit" "" Ctrl;
    Navigation [PAGE_DOWN = Char('d'), PAGE_UP = Char('u')] "scroll half a page" "" Ctrl;
    Navigation [OPEN = Enter, BACK = Esc] "open or zoom / back" "";
    Dashboard [REFRESH = Char('R'), REFRESH_ALT = Char('r')] "refresh" "";
    Dashboard [CLOSE = Char('q')] "press twice within 0.5s to quit" "";
    Dashboard [HELP = Char('?')] "search shortcuts" "";
    Display [LAYOUT = Char('o')] "rows or cards" "" Ctrl;
    Display [GRAPH = Char('g')] "graph style" "" Ctrl;
    Display [THEME = Char('t')] "theme" "" Ctrl;
    Plan [SELECT = Char('v'), WEEKS = Char('V')] "range / mark days, whole weeks on overview" "";
    Plan [TOGGLE_DAY = Char(' ')] "mark days in week / toggle day" "";
    Plan [COMMAND = Char(':')] "command palette" "";
    Plan [REPEAT = Char('.')] "repeat last change" "";
    Plan [UNDO = Char('u')] "undo" "";
    Plan [REDO = Char('r')] "redo after undo" "" Ctrl;
    Step [INCREASE = Char('+'), DECREASE = Char('-')] "adjust by count" "adjust";
    Batch [BATCH_STEPS = Char('s')] "step editor for current row" "";
    Batch [PREV_CHANGE = Char('['), NEXT_CHANGE = Char(']')] "previous / next changed workout" "";
    Batch [RESET_ROW = Char('u')] "reset selected workout" "";
    Step [APPEND = Char('A'), INSERT = Char('I'), CHANGE = Char('C')] "append / insert / clear field" "edit";
    Step [TYPE = Char('i')] "type value" "";
    Step [NAME = Char('n')] "rename workout" "";
    Step [VISUAL = Char('v')] "select steps" "select";
    Step [GROUP = Char('r')] "repeat steps / unwrap heading" "repeat";
    Step [ADD = Char('a'), ABOVE = Char('O')] "add below / above" "";
    Step [YANK = Char('y'), PASTE = Char('p'), DELETE = Char('d')] "copy / paste / delete" "";
    Step [DOWN = Char('J'), UP = Char('K')] "reorder down / up" "";
    Step [TEXT = Char('E')] "edit text" "";
    Set [LESS = Char('['), MORE = Char(']')] "nested set count" "set count";
    Set [EXPAND = Char('f')] "expand linked copies" "expand";
    Run [MARK = Char(' ')] "mark start or end" "mark";
    Run [ZOOM = Char('z')] "zoom selection" "zoom";
    Run [REPS = Char('i')] "compare reps" "reps";
    Run [TARGETS = Char('t')] "toggle pace targets" "plan";
    Run [MATCH = Char('m')] "correct lap matches" "";
    Run [START = Char('0'), END = Char('$'), START_ALT = Char('g'), END_ALT = Char('G')] "start / end" "";
    Run [HOME_KEY = KeyCode::Home, END_KEY = KeyCode::End] "start / end" "";
    Match [REP_NEXT = ROW_DOWN, REP_PREV = ROW_UP] "select rep" "rep";
    Match [LAP_PREV = LEFT, LAP_NEXT = RIGHT] "choose recorded lap" "lap";
    Match [PIN = Char(' ')] "pin current lap" "pin";
    Match [SKIP = Char('d')] "leave rep unmatched" "skip";
    Match [AUTO = Char('a')] "restore automatic match" "auto";
    Match [KEEP = Enter] "save locally" "save";
    Match [CANCEL = Esc] "cancel" "cancel";
    Review [SEND = Enter] "send after checks" "send";
    Review [DETAILS = Char(' ')] "expand change" "details";
    Review [FOLD = Char('z')] "fold week" "week";
    Review [OURS = Char('o'), THEIRS = Char('t')] "keep yours / take theirs" "";
    Quit [WRITE = Char('w')] "send and quit" "send";
    Quit [SAVE = Char('s')] "save locally and quit" "save locally";
    Quit [DISCARD = Char('d')] "discard unsent changes" "discard";
    Quit [STAY = Esc] "stay" "stay";
    Recovery [RESTORE = Char('r')] "restore draft" "restore";
    Recovery [DROP = Char('d')] "discard draft" "discard";
    Recovery [LEAVE = Char('q')] "press twice to keep saved and quit" "twice to keep";
    Picker [FILTER = Char('f')] "cycle filter" "" Ctrl;
    Picker [FAVOURITE = Char('*')] "toggle favourite" "";
    Picker [PREVIEW_UP = KeyCode::PageUp, PREVIEW_DOWN = KeyCode::PageDown] "scroll steps" "";
    Picker [PICK_DOWN = KeyCode::Down, PICK_UP = KeyCode::Up] "navigate list" "";
    Picker [PICK_J = ROW_DOWN, PICK_K = ROW_UP, PICK_N = Char('n'), PICK_P = Char('p')] "navigate list" "" Ctrl;
    Library [LIB_ADD = Char('o'), LIB_EDIT = Char('e'), LIB_DELETE = Char('d')] "create / edit / review deletion" "";
    Library [LIB_APPEND = Char('a'), LIB_INSERT = Char('i'), LIB_CHANGE = Char('c')] "append / insert / clear name" "";
    Library [LIB_YANK = Char('y'), LIB_PASTE = Char('p')] "yank current or marked / paste copies" "";
    Library [LIB_HISTORY = Char('u')] "review library history / undo" "";
    Library [LIB_CONFIRM = Char('D')] "confirm reviewed deletion" "";
    Library [LIB_RANGE = Char('v'), LIB_MARKS = Char('V')] "select range / start individual marks" "";
    Library [LIB_MARK = Char(' ')] "toggle one template" "";
    Library [LIB_ALL = Char('a')] "toggle all filtered templates" "" Ctrl;
    Library [LIB_BULK = Char('E')] "edit selection or pending copies as text" "";
    Library [LIB_SEARCH = Char('/')] "search name or folder" "";
    Library [REPLACE = Char('r'), BOTH = Char('k')] "replace template / keep both" "";
    Text [WORD = Char('w'), CLEAR = Char('u')] "delete word / line" "" Ctrl;
    Text [HOME = Char('a'), TAIL = Char('e')] "start / end of input" "" Ctrl;
    Step [FIRST = Char('g'), LAST = Char('G')] "first (press twice) / last step" "";
    Step [PLUS_ALT = Char('='), MINUS_ALT = Char('_')] "alternate increase / decrease" "";
    Scale [FLIP = Char('s'), FLIP_ALL = Char('S')] "toggle reps or duration / all workouts" "";
    Scale [INCLUDE = Char(' ')] "include or exclude workout" "";
}

impl Binding {
    fn keys(&self) -> String {
        if self.codes == [labels::FIRST, labels::LAST] {
            return format!("{0}{0}/{1}", labels::FIRST, labels::LAST);
        }
        self.codes
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("/")
    }
}
pub fn hints(scope: Scope) -> String {
    ALL.iter()
        .filter(|b| b.scope == scope && !b.hint.is_empty())
        .map(|b| format!("{} {}", b.keys(), b.hint))
        .collect::<Vec<_>>()
        .join(" · ")
}

// Actions shared between contexts keep the same key and modifier.
fn shared() -> impl Iterator<Item = (Scope, &'static str, String)> {
    use labels::*;
    [
        (
            Step,
            "rows / fields",
            format!("{ROW_DOWN}/{ROW_UP} {LEFT}/{RIGHT}"),
        ),
        (
            Step,
            "undo / redo / repeat change",
            format!("{UNDO} / {REDO} / {REPEAT}"),
        ),
        (Step, "keep / cancel", format!("{OPEN} / {BACK}")),
        (
            Library,
            "navigate templates",
            format!("{ROW_DOWN}/{ROW_UP} {PICK_J}/{PICK_K}"),
        ),
        (Library, "filter All / Pace / Power", FILTER.to_string()),
        (Library, "edit current or marked", OPEN.to_string()),
        (
            Library,
            "previous / next change",
            format!("{PREV_CHANGE}/{NEXT_CHANGE}"),
        ),
        (Library, "scroll preview", format!("{PAGE_DOWN}/{PAGE_UP}")),
        (Picker, "scroll preview", format!("{PAGE_DOWN}/{PAGE_UP}")),
        (Library, "rename / reload", format!("{NAME} / {REFRESH}")),
        (
            Library,
            "paste folder / inspect",
            format!("{LEFT}/{RIGHT} {ROW_DOWN}/{ROW_UP}"),
        ),
        (
            Batch,
            "inspect / scroll steps",
            format!("{ROW_DOWN}/{ROW_UP} {PAGE_DOWN}/{PAGE_UP}"),
        ),
        (Batch, "edit all as text", format!("{LIB_EDIT}/{TEXT}")),
        (Batch, "apply to draft / cancel", format!("{OPEN} / {BACK}")),
        (
            Run,
            "cursor / jump ten",
            format!("{LEFT}/{RIGHT} {EARLIER}/{LATER}"),
        ),
        (
            Run,
            "select lap / switch session",
            format!("{ROW_DOWN}/{ROW_UP} {NEXT}/{PREV}"),
        ),
        (
            Picker,
            "change source / add template",
            format!("{NEXT}/{PREV} {OPEN}"),
        ),
        (
            Progress,
            "adjust workout / exclude",
            format!("{INCREASE}/{DECREASE} {INCLUDE}"),
        ),
        (Scale, "adjust by 5%", format!("{INCREASE}/{DECREASE}")),
        (
            Week,
            "choose week / apply / cancel",
            format!("{ROW_DOWN}/{ROW_UP} {OPEN}/{BACK}"),
        ),
        (
            Move,
            "carry / drop / cancel",
            format!("{LEFT}{ROW_DOWN}{ROW_UP}{RIGHT} {OPEN}/{BACK}"),
        ),
    ]
    .into_iter()
}
pub fn entries() -> impl Iterator<Item = (String, String)> {
    ALL.iter()
        .map(|b| (b.scope, b.description, b.keys()))
        .chain(shared())
        .map(|(scope, desc, key)| (format!("{scope:?} · {desc}"), key))
}

#[test]
fn no_shortcut_collisions_in_a_scope() {
    for (i, b) in ALL.iter().enumerate() {
        for a in &ALL[..i] {
            if a.scope == b.scope {
                assert!(
                    b.codes.iter().all(|k| !a.codes.contains(k)),
                    "{}",
                    b.description
                );
            }
        }
    }
}
