# Intervals.icu TUI

Weekly running dashboard: actual vs. planned load, distance, moving time, and easy/hard minutes, plus daily fitness, fatigue, and Form. A Days panel lays out the selected week's planned workouts against the runs you did, and any day opens into its run: pace and heart rate over time, measured ranges, and per-lap statistics.

Requires Rust and Bash on macOS or Linux. Supply your Intervals.icu API key through the `INTERVALS_API_KEY` environment variable, then run `./intervals-weeks.sh`. The default window is four weeks on either side of today; pass `2` for two on either side.

- `?` opens searchable shortcuts. Filter by action or key, use arrows to scroll, Esc to return. `O` starts a blank workout directly.
- In `W` review, `Space` expands a workout with its previous and proposed steps. `z` folds or opens a week.
- `Tab` / `Shift-Tab`: cycle panels.
- `h` `j` `k` `l` move through what the focused panel lays out, wrapping at the edges: weeks down the overview, workouts in the Days panel (rows or the card grid), weeks across the bar charts, and days across the fitness and form charts. `j` / `k` visit every workout of a day before leaving it; `×2` marks a planned workout that is on the day twice, and a card shows `1/2` when the day has more workouts than it draws.
- `H` / `L`: the same weekday a week earlier or later in the Days panel, or the week before or after in the fitness and form charts. Outside the Days panel a new week opens on its Monday, or on today in the current week; the charts light that week and dim the rest.
- `y` copies the planned workout under the cursor, or the week on the overview. `p` or `P` pastes from the cursor's day on. A yanked week lands weekday to weekday. Pasting adds next to what is there and never replaces. Finished workouts can be yanked too; the copy is a new plan.
- `v` / `V`: select days or weeks, then `y`, `d` or `m`. `H` / `L` extend by a week; `Esc` drops the selection.
- `m`: pick up the workout or selection, carry it with `h` `j` `k` `l` `H` `L`, `Enter` to drop it, `Esc` to put it back.
- `e`: edit the planned workout's steps. `j` / `k` pick a step and `h` / `l` its duration or pace; `+` / `-` adjust it, `i` types a value, `a` adds a step, `r` turns one into a repeat, `d` deletes one and `n` renames. `Enter` keeps the result, `Esc` drops it. A name such as `Sub-T 8x3m` follows the steps.
- `o`: plan a new workout on the cursor's day, from a template in your Intervals.icu library. Type to filter; the picked one shows on the dashboard before `Enter` adds it. `Empty workout` starts from an easy half hour in the step editor. Templates with power targets say `power`, as their load means little for running.
- `S`: save the workout under the cursor to your library, under a name and in a folder you pick or make. This goes out right away and leaves the calendar alone. Where the folder has that name already, you choose to replace it or keep both.
- `E`: edit the planned workout as text in `$VISUAL`, `$EDITOR` or `vi`: its name, its date and its steps in Intervals.icu's notation. Load, time and easy/hard follow before anything is sent. A line that can't be read is named, and `Enter` reopens the editor with what you typed. `L?` marks a workout whose load can't be computed because it has power or heart rate targets.
- `<` / `>`: scale the workout, selection or week to 90% or 110%, in a sheet that shows every workout before and after. Again for 10% further, `+` / `-` for 5%. Easy runs go to the nearest 5 minutes and intervals lose or gain reps; `s` makes reps shorter or longer instead, `Space` leaves a workout out, `Enter` applies.
- `:`: every operation by name, filtered as you type. `progress` takes each workout one step up (a rep more, a minute per long rep, 5 minutes for an easy run; recovery runs stay), `swap with week` trades two weeks, `copy to week` copies one, and `rename` renames.
- `.`: repeat the last delete, paste, scale or progress.
- `d`: delete the planned workout under the cursor, or on the overview the whole week's. Nothing leaves the terminal: edits collect in a draft, its line under the page shows what they do to the week's load and Form, and changed workouts carry `+` new, `~` changed, `↷` moved or `-` deleted. A workout you have already run is locked.
- `u` / `Ctrl-R`: undo and redo. Quitting with unsent changes asks first.
- `:w` or `W`: review the draft and send it to Intervals.icu. Review checks the server version and the 20-event daily limit again before sending. If a workout was changed elsewhere, choose your version or theirs. For an already deleted workout, press `t` to dismiss the pending deletion. `:wq` sends and quits, `:q!` quits without sending. `:revert` lists the last 50 sends for this athlete and loads a reversal as a draft. It stops if the reversal would overwrite unsent edits. Older shared journal files stay intact. A legacy send appears only when a workout still matches this athlete's loaded calendar.
- `Ctrl-O`: switch the Days panel between rows and cards.
- `Ctrl-G`: draw line charts as braille dots, solid blocks or box-drawing lines.
- `Ctrl-T`: cycle colour themes: classic (your terminal's palette), midnight, ember, forest, neon, and the pastels sorbet, lavender and mint.
- `R`: refetch everything from Intervals.icu without leaving; the footer shows progress, and the selected day stays selected.
- `Ctrl-D` / `Ctrl-U`: scroll half a page.
- `Enter`: on the overview, jump to the week's days; on the Days panel, open the selected workout; on a chart, zoom it. In a zoom, `h` / `l` inspects and pans.
- `q`: go back, or quit from the dashboard.

Inside `o`, Tab and Shift-Tab cycle Library, Recent, Favourites and Calendar. Calendar searches scheduled workouts in the loaded weeks, including completed plans. `Ctrl-F` cycles All, Pace and Power. `*` toggles a local favourite, and PgUp/PgDn scroll the preview. Recent keeps the last 12 templates added to drafts. Both lists store local copies per athlete. `Ctrl-J` and `Ctrl-K` also navigate pickers.

Inside `e`, use `gg` and `G` for the first and last steps. `3+` applies three increments, `.` repeats the last adjustment. Use `A` above, `a` below, `J` and `K` to reorder, and `y` / `p` to copy a step or a whole repeat at its heading. Select consecutive plain steps with `v`, move to the other end, then press `r` or a count such as `4r` to group them. The profile marks each occurrence. For nested sets, select steps inside a repeat, or select a repeat heading through the last complete block. `3r` links three copies. `[` and `]` adjust the set count. Duration, target and inner count edits update all copies. `f` expands copies for independent edits. Enter and `E` expand them into standard Intervals.icu notation, so reopening shows the individual copies.

Accepted draft changes are checkpointed locally under `$XDG_STATE_HOME/intervals-weeks` (default `~/.local/state/intervals-weeks`), per athlete. After an interruption use `r` to restore, `d` to discard, or `q` to leave the checkpoint for later. Only the first simultaneous session owns recovery. Press `s` at the unsent quit prompt to save locally and exit. Restoring a draft brings back its dashboard undo and redo history. Unaccepted previews stay in memory. Inside the step editor, `u` and `Ctrl-R` undo and redo individual changes. After Enter the workout is one dashboard undo step.

In a day:

- `h` / `l`: move the cursor through the run; `H` / `L` jump ten steps; `0` / `$` go to the start or end.
- `Space`: mark a point, then mark another to measure time, distance, pace, and average and maximum heart rate between them.
- `z` zooms both charts to a completed range or lap. The time axis stays relative to run start. Esc zooms out before clearing the selection.
- `t` toggles shaded pace targets on paired runs. `i` jumps between charts and rep comparisons, or straight to laps when no targets are available. Moving the graph cursor returns to the charts. The comparison uses recorded work laps in Z3 or above in order, allowing extra and missing laps. A candidate must be within 25% of the prescribed duration and start within 75% of one rep duration of its planned start. When all starts and durations agree, a complete set can shift together to allow for a longer warmup. Unmatched reps stay blank. With no matches it uses scheduled windows from run start, including elapsed pauses. The delta is seconds per km outside the target, negative for faster. Missing and partial intervals are marked separately. The detected lap table remains independent.
- `j` / `k` step through laps and wrap at either end. The table follows the selection, and the graph highlights the measured range.
- `Tab`: switch between sessions on days with more than one.
- `Esc`: clear the range, or go back when there is none.

Easy is Z1-Z2; hard is Z3 and above. A run's minutes count per lap, by the lap's average zone, the way a planned workout counts per step, so a few seconds past the Z2 bound on an easy run stay easy. Runs without zoned laps fall back to Intervals.icu's per-second zone times. The easy/hard target is 75%/25% of zoned minutes. Form is fitness minus fatigue; `~` marks projections. Zone profiles and graph colours follow your Intervals.icu pace and heart-rate zones, from teal (Z1) through green, yellow, orange and red. Each lap or step keeps at least one column in a profile, so short recoveries still separate the reps. Laps are the intervals Intervals.icu detects, which follow the reps of a structured workout. The display process keeps the API key so it can fetch a run's streams when you open its day. The Days layout, graph style and theme are saved to `~/.config/intervals-weeks/settings.json` (or under `$XDG_CONFIG_HOME`).
