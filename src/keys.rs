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
}
use Scope::*;
struct Binding {
    scope: Scope,
    codes: &'static [KeyCode],
    description: &'static str,
    hint: &'static str,
    control: bool,
}

macro_rules! shortcuts {
    ($($scope:ident [$($key:ident = $code:expr),+] $description:literal $hint:literal $($modifier:ident)?;)*) => {
        $($(pub const $key: KeyCode = $code;)+)*
        const ALL: &[Binding] = &[
            $(Binding {
                scope: $scope,
                codes: &[$($key),+],
                description: $description,
                hint: $hint,
                control: shortcuts!(@control $($modifier)?),
            },)*
        ];
    };
    (@control Ctrl) => { true };
    (@control) => { false };
}

shortcuts! {
    Navigation [NEXT = Tab, PREV = BackTab] "switch panels" "";
    Navigation [PAGE_DOWN = Char('d'), PAGE_UP = Char('u')] "scroll half a page" "" Ctrl;
    Navigation [OPEN = Enter, BACK = Esc] "open or zoom / back" "";
    Dashboard [REFRESH = Char('R'), REFRESH_ALT = Char('r')] "refresh" "";
    Dashboard [CLOSE = Char('q')] "quit" "";
    Dashboard [HELP = Char('?')] "search shortcuts" "";
    Display [LAYOUT = Char('o')] "rows or cards" "" Ctrl;
    Display [GRAPH = Char('g')] "graph style" "" Ctrl;
    Display [THEME = Char('t')] "theme" "" Ctrl;
    Plan [SELECT = Char('v'), WEEKS = Char('V')] "select days or weeks" "";
    Plan [COMMAND = Char(':')] "command palette" "";
    Plan [REPEAT = Char('.')] "repeat last change" "";
    Plan [UNDO = Char('u')] "undo" "";
    Plan [REDO = Char('r')] "redo after undo" "" Ctrl;
    Step [INCREASE = Char('+'), DECREASE = Char('-')] "adjust by count, e.g. 3+" "adjust";
    Step [TYPE = Char('i')] "type value" "type";
    Step [NAME = Char('n')] "rename workout" "";
    Step [VISUAL = Char('v')] "select steps" "select";
    Step [GROUP = Char('r')] "repeat selection, e.g. 3r" "repeat";
    Step [ADD = Char('a'), ABOVE = Char('A')] "add below / above" "";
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
    Match [REP_NEXT = Char('j'), REP_PREV = Char('k')] "select rep" "rep";
    Match [LAP_PREV = Char('h'), LAP_NEXT = Char('l')] "choose recorded lap" "lap";
    Match [PIN = Char(' ')] "pin current lap" "pin";
    Match [SKIP = Char('d')] "leave rep unmatched" "skip";
    Match [AUTO = Char('a')] "restore automatic match" "auto";
    Match [KEEP = Enter] "save locally" "save";
    Match [CANCEL = Esc] "cancel" "cancel";
    Review [SEND = Enter] "send after checks" "send";
    Review [DETAILS = Char(' ')] "expand change" "details";
    Review [FOLD = Char('z')] "fold week" "week";
    Review [OURS = Char('o'), THEIRS = Char('t')] "keep yours / take theirs" "";
    Quit [WRITE = Char('w')] "review and send" "send";
    Quit [SAVE = Char('s')] "save locally and quit" "save locally";
    Quit [DISCARD = Char('d')] "discard unsent changes" "discard";
    Quit [STAY = Esc] "stay" "stay";
    Recovery [RESTORE = Char('r')] "restore draft" "restore";
    Recovery [DROP = Char('d')] "discard draft" "discard";
    Recovery [LEAVE = Char('q')] "keep saved and quit" "keep";
    Picker [FILTER = Char('f')] "cycle filter" "" Ctrl;
    Picker [FAVOURITE = Char('*')] "toggle favourite" "";
}
impl Binding {
    fn keys(&self) -> String {
        self.codes
            .iter()
            .map(|k| match k {
                Char(c) if self.control => format!("Ctrl-{}", c.to_ascii_uppercase()),
                Char(' ') => "Space".into(),
                Char(c) => c.to_string(),
                BackTab => "Shift-Tab".into(),
                _ => format!("{k:?}"),
            })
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

pub fn entries() -> impl Iterator<Item = (String, String)> {
    ALL.iter()
        .map(|b| (format!("{:?} · {}", b.scope, b.description), b.keys()))
        .chain(
            [
                ("Navigation · move / change weeks", "hjkl / H L"),
                ("Step · rows / fields / first / last", "j k / h l / gg / G"),
                ("Step · undo / redo / repeat change", "u / Ctrl-R / ."),
                ("Step · keep / cancel", "Enter / Esc"),
                ("Run · cursor / jump / ends", "h l / H L / 0 $"),
                ("Run · select lap / switch session", "j k / Tab"),
                (
                    "Picker · navigate / accept / source",
                    "Ctrl-J K / Enter / Tab",
                ),
            ]
            .into_iter()
            .map(|(a, b)| (a.into(), b.into())),
        )
}

#[test]
fn no_shortcut_collisions_in_a_scope() {
    for (i, b) in ALL.iter().enumerate() {
        for a in &ALL[..i] {
            if a.scope == b.scope && a.control == b.control {
                assert!(
                    b.codes.iter().all(|k| !a.codes.contains(k)),
                    "{}",
                    b.description
                );
            }
        }
    }
}
