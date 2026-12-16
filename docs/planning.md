# Planning workouts from the TUI

Create, edit, copy, move and delete planned workouts without leaving the dashboard.
Sections 1 to 11 say what gets built and why. Section 12 cuts it into phases and tracks them.

## 1. The flow it has to serve

> Last week was good except for one day. Select it with `V`, yank, go to next week, paste,
> move to the day that should change, edit it with `:`, `<` `>` or `e`, then `:w`.

Every decision below is checked against that flow first, then against deloading a week,
progressing one, and cleaning up stray workouts.

## 2. Decisions

| Question | Decision | Reason |
|---|---|---|
| How do you edit? | Keys on the calendar, a `:` palette for operations with settings, `$EDITOR` for one or more workouts as text | Small edits stay one key; week-sized ones show their effect before you commit |
| When does Intervals.icu change? | On `:w` or `Enter` in `W` review | Edits are a draft until then |
| Does paste replace? | Never. `p` always adds next to what is there | Vim does not override either; `d` and `u` make cleaning up cheap |
| Does moving onto a busy day swap? | No, both workouts stay on that day | Same rule as paste |
| How do you delete? | `d`, one key, on the workout under the cursor or the selection | `u` undoes, `Ctrl-R` redoes |
| Duplicate workouts | All of them show and count | They cannot be cleaned up while hidden |
| Quitting with unsent changes | Prompts, like Vim's `:confirm q` | `:q!` discards, `:wq` sends and quits |
| Finished workouts | A workout paired with a run is locked | It is history |
| Templates | Your Intervals.icu workout library, read and write | They stay usable on the website |
| Scaling rules | Fixed, in section 8 | Predictable beats configurable |

The lock is on the paired **workout**, not on the day. 11-27 has a finished "Easy 50m" and an
unpaired copy of it; locking the day would make that copy impossible to delete.

## 3. What exists today

Findings from the code and the live account, 2026-12-14.

- `Report::fill` (`src/data.rs`) drops a planned workout when day, name and moving time match an
  earlier one (`seen.insert`). 11-27 therefore shows and counts one "Easy 50m" of two.
- `day_card` (`src/days.rs`) draws only a day's first workout and reduces the rest to `+1`. The
  selection is a day, so a second workout cannot be pointed at.
- In the Days panel `H` and `L` act as `h` and `l` (`navigate` lowercases the key). There is no
  way to change week without leaving the panel.
- `Report` keeps only derived values. Name, description, pairing and `updated` are needed to
  edit, and are thrown away after `fill`.
- All requests go through a `curl` subprocess that can only GET.
- 30 of the 37 library workouts have power targets (`- 45m z2` means a power zone), among them 6
  of the 7 in the "Workouts" folder. Their load is wrong for running: "Hills/VO2Max" says 818.

### Numbers the draft can compute itself

Checked against all 51 planned workouts from 2026-11-06 to 2026-12-27.

| Value | Formula | Match |
|---|---|---|
| Load | `round(hours * m * m / 100)`, `m` = time-weighted mean of each step's pace range midpoint, in % of threshold | 51 of 51 |
| Minutes per zone | each step's whole duration goes to the zone of its range midpoint | 51 of 51 |
| Fitness, fatigue | `x += (load - x) * (1 - exp(-1 / n))`, `n` = 42 and 7 | within 0.00001 over 17 days |
| Distance | `m / 100 * threshold * seconds` | exact under today's threshold; workouts saved under an older one keep their old distance on the website until edited |

So everything a draft shows is exact. Distances given in a step count as they are, with their time
rounded to the second. `z2 Pace` runs between that zone's bounds; zone 1 starts at 80% of its upper
bound and zone 7 ends at 110% of its lower one.

## 4. Model

```rust
/// Server id, or a uuid made here for a workout that has not been sent yet.
enum PlanKey { Sent(i64), New(Uuid) }

struct PlanEvent {
    key: PlanKey,
    start: NaiveDateTime,        // the time of day survives a move
    sport: String,
    name: String,
    description: String,         // the source of truth, as on the website
    metrics: Metrics,            // from the server, or computed once the description changes
    paired: bool,                // locked
    updated: Option<String>,     // for conflict detection
    extra: Extra,                // target, indoor, color, tags: copied along by yank
}

struct Metrics { secs: f64, meters: f64, load: Option<f64>, zones: [f64; 7], steps: Vec<Step> }

struct Change { base: Option<PlanEvent>, now: Option<PlanEvent> }   // no base = new, no now = deleted

struct Draft {
    changes: BTreeMap<PlanKey, Change>,              // `base` is the version the edit started from
    undo: Vec<Snapshot>, redo: Vec<Snapshot>,        // earlier `changes`, plus the cursor
}

struct Register { span: Span, events: Vec<(u16, PlanEvent)> }   // day offset from the start
enum Span { Days, Weeks(u16) }
```

- `Report` gains `events: Vec<PlanEvent>`. Week totals, calendar and Form derive from
  `events` with `changes` applied, through one pure function used for both the plain and the
  drafted dashboard. `fill` keeps the actual side only.
- Undo stores earlier `changes`, not inverse operations, so a refresh that replaces `events`
  leaves the draft and its history valid.
- A change that returns a workout to its original state removes the entry. Deleting a workout
  that was never sent does too.
- Form: the wellness endpoint returns projected fitness and fatigue for future days. The draft adds
  the effect of each day's load difference to those, using the formula above. A difference on
  today counts only while today has no run.
- Nothing persists between sessions except the journal (section 7). No migration.

### Modules

| File | Role |
|---|---|
| `src/workout.rs` (new) | Pure. A planned workout and its file for the editor |
| `src/script.rs` (new) | Pure. Workout text to steps and back |
| `src/external.rs` (new) | Hands the terminal to `$EDITOR` and takes it back |
| `src/planner.rs` (new) | The draft's keys and modes on the dashboard |
| `src/draft.rs` (new) | Pure. Draft, undo, register, diff for the review, conflict merge |
| `src/api.rs` (new) | All network access, and the only place that reads `INTERVALS_API_KEY` |
| `src/journal.rs` (new) | Sent changes on disk |
| `src/adjust.rs` (new) | Pure. Scaling, progression and names that follow |
| `src/palette.rs`, `src/operations.rs`, `src/sheet.rs`, `src/steps.rs` (new) | Drawing and key handling for `:`, operation sheets and the step editor |
| `src/data.rs` | Report and derivation; loses `get` and `api_key` |
| `src/interactive.rs` | Modes and the event loop; holds no date or load arithmetic |

### Dependencies

| Need | Choice | Why |
|---|---|---|
| HTTP | `ureq` 3 with rustls, replacing `curl` everywhere | Writes need status codes, error bodies and request bodies. `curl` with the key on stdin has no clean way to take a body as well |
| Fuzzy search | `nucleo-matcher` | Helix's matcher |
| Text fields | `tui-input` | Cursor and Unicode handling is solved |
| Ids, temp file | `uuid` v4, `tempfile` | Standard |
| Ctrl-C while the editor runs | `signal-hook` | It must not take the draft along; crossterm brings the crate already |
| Authorization header | `base64` | Standard |
| Workout text | Written here | No Rust crate reads it, and the API has no endpoint that parses without saving |

## 5. Keys

These work on the overview, where a line is a week, and in the Days panel, where the cursor is on
one workout.

| Key | Days panel | Overview |
|---|---|---|
| `h j k l` | move; `j`/`k` visit every workout of a day before leaving it | `j`/`k` weeks |
| `H J K L` | switch panels by direction, wrapping at edges | same |
| `[` / `]` | previous / next week, same weekday | previous / next week |
| `v` | select days from here, across weeks with `[`/`]` | |
| `V` | mark this day, move and use `Space` to toggle others | select weeks, extend with `j`/`k` |
| `y` | yank the workout or selection | yank the week or selection |
| `d` | delete it, into the register | same |
| `p` | paste alongside or repeat one day on all selected days | paste into the week |
| `m` | pick up the workout or selection, `h j k l H L` to carry, `Enter` to drop, `Esc` to put back | same, for the week |
| `<` / `>` | open the scale sheet at 90% / 110%; pressed again, 10% further | same, for the week |
| `e` / `E` | open workout or selection as text | open all editable workouts as text |
| `s` | step editor or selection review | review the week |
| `n` | rename this workout | |
| `o` | new workout on this day | same |
| `b` | manage library templates | same |
| `S` | save this workout to the library | |
| `.` | repeat the last delete, paste, scale or progress here | same |
| `u` / `Ctrl-R` | undo / redo | same |
| `:` | palette and commands | same |
| `W` | review the draft before sending | same |
| `Esc` | drop the selection | same |

- Yanking reads, so finished workouts can be yanked; the copy is a fresh, unlocked plan. Runs
  without a plan are not copied.
- On a selection, `d`, `m` and scaling skip locked workouts and the footer says how many. On a
  single locked workout they do nothing and say why.
- `d` on a week deletes every unlocked workout in it. There is no confirmation; `u` is the way back.
- Pasting past the loaded weeks is refused whole, never cut short.
- `r`/`R` stays refresh, and is distinct from `Ctrl-R`.

### Commands

An exact command wins over a fuzzy match on an operation's name.

| Command | Does |
|---|---|
| `:w` | send automatically after checks pass |
| `:review` | review the draft, then `Enter` sends |
| `:wq`, `:x` | the same, then quit once sent |
| `:q` | quit; prompts when there are unsent changes |
| `:q!` | quit and discard |
| `:revert` | pick an earlier send and load its reversal as a draft |

`qq` within half a second and `Ctrl-C` on the dashboard behave like `:q`. A second `Ctrl-C` at the prompt quits.

## 6. What you see

Markers use existing roles, so all themes work without new colours: `+` new in `EASY`, `~` changed
in `ACCENT`, `-` deleted in `HARD` with the row dimmed to `EDGE`, `↷` moved in `PLAN`. A deleted
workout stays visible at its place until sent, and the cursor can rest on it.

- **Days, rows:** one line per workout, marker before the time. Duplicates (same day, name and
  length) show `×2` after the name in `MUTED`.
- **Days, cards:** a day with several workouts draws the one under the cursor, with `1/2` on its
  bottom border instead of `+1` in the header, which has no room beside a status.
- **Overview and charts:** planned values follow the draft. A changed week carries `~`.
- **Draft line:** while a draft exists, the footer's first line reads
  `DRAFT 7 changes · load 328 → 236 · Form Sun -10 → -4 · :w send · u undo`.
- **No draft:** the dashboard looks exactly as it does now.

### Review sheet (`W` or `:review`)

```
╭ Send to Intervals.icu · 3 changes ───────────────────╮
│ ~ Tue 22  Sub-T 2x12m → Sub-T 2x10m    50m → 46m     │
│ ↷ Thu 24  Sub-T 4x6m  → Wed 23                       │
│ - Sun 27  Easy 70m                     70m · L62     │
│                                                      │
│ 12-21  load 328 → 260   easy/hard 79/21 → 74/26      │
│ Form   Sun 27   -9 → -2                              │
╰ Enter send · j/k scroll · Esc back ──────────────────╯
```

`:w` without changes says `Nothing to send`.

### Messages

| When | Text |
|---|---|
| Locked workout | `Already run, so it's locked · y still copies it` |
| Selection had locked workouts | `2 already run, left as they are` |
| Paste with an empty register | `Nothing yanked` |
| Paste outside the loaded weeks | `Past the loaded weeks · start with a higher week count` |
| Quit with a draft | `3 unsent changes · w send · d discard · Esc stay` |
| Sending | `Sending 2 of 3…` |
| Sent, which also clears undo: the server has it now | `Sent 3 changes · :revert undoes them` |
| Failed part way | `Sent 2 of 3 · <reason> · the rest is still in your draft · :w retries` |
| Offline or rejected key | `Couldn't reach Intervals.icu` / `Intervals.icu rejected the API key` |
| Changed on the website | `Changed on Intervals.icu too · o keep yours · t take theirs` |
| Text that can't be read | `Line 4: "12mm" isn't a duration · e edit again · Esc drop the edit` |
| Empty library | `Your Intervals.icu library is empty · S saves the workout under the cursor` |

## 7. Sending

1. Refetch the events in the affected range.
2. A workout whose `updated` differs from when the draft was made, or that is gone, is a conflict. It
   is marked in the review, and `Enter` waits until each one has `o` or `t`.
3. Create, then update, then delete, so a failure never loses a workout that has no replacement yet.
   - Create: `POST /events/bulk?upsert=true`, with the draft's uuid as `external_id`. A retry after a
     lost response then updates instead of duplicating. `uid` with `upsertOnUid` does not do this:
     the server replaces the uid it is given, and the retry made a second workout.
   - Update and move: `PUT /events/{id}` with only the changed fields.
   - Delete: `PUT /events/bulk-delete`.
4. Each success leaves the draft at once. Whatever fails stays in it.
5. Append what was sent, with the originals, to the journal. Then refetch the report.

The journal is `$XDG_STATE_HOME/intervals-weeks/journal.jsonl`, or under `~/.local/state`, mode 0600,
last 50 sends. `:revert` builds a normal draft from an entry, so it passes the same review and
conflict check. A workout that was deleted comes back under a new id.

Refreshing with `R` keeps the draft. Sending runs in a background thread, as refresh does.

### Security

- The key already reaches this process for streams. With `ureq` it goes into one Authorization
  header to `https://intervals.icu` and nowhere else. Errors never include request headers.
- `$EDITOR` starts with `INTERVALS_API_KEY` removed from its environment.
- The journal and the temp file hold workouts, never the key.

## 8. Changing a workout

### Text

A description is kept as lines. Only the lines an edit touches are rewritten; everything else goes
back byte for byte, including anything this parser does not know.

Understood: headings, `Nx`, and `- <duration> [words] <target> [Pace] [n% HR] [intensity=kind]`, with
durations such as `11m`, `1m30s`, `45s`, `1h5m` and distances in `km` and `mtr`, and targets as
`72-76% Pace`, `95% Pace`, `z2 Pace`, `5:30/km` or the same without `Pace`, which means power.

As on the server, a block of steps ends at an empty line, and `Nx`, `Warmup` and `Cooldown` count only
above the first step of a block. `400m` is 400 minutes; metres are `400mtr`. Steps the server would
silently drop, such as `- stretch` or `- 10min 75% Pace`, are reported when an edit adds them.

A workout with a line or a power target that gives no pace still sends fine. Its load shows `L?`, week
totals leave it out and say so with a trailing `+`, and the server's number replaces it after sending.

### Step editor, `s`

`j`/`k` step, `h`/`l` field, `+`/`-` adjust, `i` type a value, `a` add a step, `r` repeat it with a
rest, `d` delete one, `E` as text, `Enter` keep, `Esc` drop the edit. It opens on the repeat count.
Use `r` on a count to remove the repeat and keep its steps. Use `O` to add a step above.
`A` appends, `I` inserts at the start and `C` clears the field before typing.
Adjusting moves reps by 1, work and easy steps by 1 minute (5 seconds below a minute), rests by 15
seconds and a pace range by 1%. Profile, time and load follow every key, and so does the dashboard
behind it. `a` on the warm-up or cool-down puts a steady step between the two.

The name follows the steps when it contains their old size: `2x12m` in "Sub-T 2x12m", `45m` in
"Easy 45m". A name that doesn't match its steps is left alone. `n` edits it directly.

### As text, `e` or `E`

`$VISUAL`, then `$EDITOR`, then `vi`. The file holds `name:`, `date:`, a blank line and the
description. An unchanged file or a non-zero exit (`:cq`) changes nothing.
Multiple workouts share a buffer with numbered headings in a fixed order. With an active
selection, `Enter` also opens the editor. Library templates omit the date.

Use `:wq` to review the changes. Inspect each workout with `j`/`k`, jump between changed
workouts with `[`/`]`, scroll with `Ctrl-D`/`Ctrl-U`, reset one row with `u` or cancel
with `Esc`. Press `e` to revise the full file. Vim starts on the selected section or the
line that failed validation. Line numbers count from the top of the file.

On the calendar, `s` opens the current row in the step editor. Press `Enter` to
apply the calendar edits to the draft in one undo step. In the library, `Enter` saves
directly to Intervals.icu.

### Scale

Paces and rests stay. With `f` as the volume:

| Part | Rule |
|---|---|
| Reps | `round(reps * f)`, at least 1 |
| Steady steps | to the nearest 5 minutes, at least 5 |
| Warm-up | `round(min * f)`, not below 10 minutes, never longer than it was when `f` < 1 |
| Cool-down | the same, not below 8 minutes |

The sheet can switch from fewer reps to shorter reps, with `s` for one workout and `S` for all: the
count stays and each rep becomes `min * f`, to the nearest 30 seconds. Nothing grows when scaling down or
shrinks when scaling up. It lists every workout as `old → new`, or `no change` where
rounding lands on the same workout (4x6 at 90%).

Reference case: at 70%, the original week of 12-14 gives Recovery 15m, 2x8m, Easy 30m, 3x6m,
Easy 30m, 6x3m and 50m, with 10 minute warm-ups and 8 minute cool-downs, load 236. This is the deload
made by hand that day, and it is a test.

### Progress

One notch per workout: reps of 4 minutes or less gain a rep, longer ones a minute each, easy runs 5
minutes. Where a workout has both, as with strides, the larger part grows. Recovery runs stay. This is the pattern of the last weeks: 7x3 to 8x3, 4x5 to 4x6, 2x11 to 2x12.
Every line in the sheet can be adjusted or switched off before `Enter`.

## 9. Palette

`:` lists operations with their key beside them, filtered as you type: new workout, edit steps, edit as
text, rename, scale, progress, swap with week, copy to week, move, delete, save to library, revert.
Swap trades the unlocked workouts of two weeks. Each sheet previews on the panels behind it, and the
preview joins the draft as one undo step on `Enter`.

## 10. Library

- `o` opens a fuzzy list of the library with folder, profile, time and load, then `Empty workout`.
  Inserting copies the description as it is. The picked template shows on the dashboard meanwhile.
- Folders come before plans, and a workout that occurs more than once is listed once: the "Sherman"
  plan repeats its workouts up to 8 times, and the library of 37 has 15 different ones.
- Load and time are computed under today's threshold, not taken from when the template was saved.
- The library is fetched in the background, so a failure only takes the templates away.
- Workouts with power targets say `power` in `ORANGE` instead of a load.
- `S`, or `:save to library`, saves the workout under the cursor, also one that has been run: name, then folder, with
  `New folder…` as the last entry. `PLAN` folders are not offered for saving.
- A workout of that name in that folder asks `Replace or keep both`.
- Saving goes out immediately, since it does not touch the calendar, and the footer confirms it.

## 11. Not included

Editing finished workouts, sports other than running, races and notes, targets by heart rate
alone, and applying Intervals.icu plans.

## 12. Phases

| # | Phase | Status |
|---|---|---|
| 0 | Every workout visible and reachable | done |
| 1 | Draft and delete | done |
| 2 | Sending | done |
| 3 | Select, yank, paste, move | done |
| 4 | Workout text and `E` | done |
| 5 | Step editor and new workouts | done |
| 6 | Palette, scale, progress, swap | done |
| 7 | Library | done |

**0. Every workout visible and reachable.** Remove the dedup. The cursor becomes a day and a workout in
it, in rows, cards and the day view. `[`/`]` change week in the Days panel. `×2` and `1/2` markers. Fix
the standing `chunks_exact` lint so clippy can run with `-D warnings`.
*Done when:* 11-27 shows both "Easy 50m" in rows and in cards, the cursor lands on each, that week's plan
counts both, and `]` on a Tuesday lands on the next Tuesday.

**1. Draft and delete.** `PlanEvent` in the report, one derivation for plain and drafted, `draft.rs`, `d`,
`u`, `Ctrl-R`, markers, the draft line, Form by difference, and the quit prompt with discard and stay.
*Done when:* deleting a workout dims its row and changes the week's load, easy/hard and the Form line;
`u` restores the previous screen and `qq` prompts.

**2. Sending.** `api.rs` on `ureq` for every request, the review sheet, `:w`, `W`, `:wq`, `:q!`, conflicts,
journal, `:revert`, and `w` in the quit prompt. Remove curl from the README. Confirmed on the
scratch week: `upsert` does not duplicate, and a `PUT` of `start_date_local` alone moves a workout.
*Done when:* a deleted scratch workout is gone from the website, `:revert` then `:w` brings it back, and an
edit made on the website in between is reported instead of overwritten.

**3. Select, yank, paste, move.** `v`, `V`, `y`, `p`, `m`, `.` for these, on both panels.
*Done when:* `V y j p :w` on the overview copies a finished week into an empty one, weekday to weekday, and
pasting twice leaves two of each.

**4. Workout text and `E`.** `script.rs` with metrics. Tests: every line shape in the account returns
unchanged, and computed load and zones equal the server's for the cases in section 3.
*Done when:* changing `12m` to `10m` in the editor updates load, profile and Form before sending, and the
server's load after sending is the same number.

**5. Step editor and new workouts.** `s`, rename, `o` with an empty workout.
*Done when:* 8x3 becomes 6x3 with two presses of `-` and the name follows.

**6. Palette, scale, progress, swap.** Fuzzy `:`, the sheets, `<`, `>`, `.` for both.
*Done when:* the reference deload in section 8 comes out of `V <` at 70%, and swapping two weeks twice
leaves no changes.

**7. Library.** Templates in `o`, `S`, folders.
*Done when:* a saved workout appears on the website and can be inserted on another day.

### Rules for every phase

- **Gates:** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`.
- **Look at it:** drive the app in tmux in rows and cards, at 160 and 80 columns, in classic and one
  pastel theme.
- **Never touch existing workouts when testing.** Automated tests talk to a local stub. Live checks use one
  empty week about 10 weeks ahead, stop if it isn't empty, and leave it empty.
- **Reuse:** `ui::panel`, the colour roles in `ui.rs`, `days::profile`, `clock`, `pace`, `zone_color`,
  `status` and `TINT_STYLE`. A new colour has to become a role in `theme.rs`.
- **Every failure is on screen** with a way forward, and never costs a draft.
- **README:** keys are documented in the phase that adds them.
