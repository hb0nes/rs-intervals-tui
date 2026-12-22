<div align="center">

# Intervals.icu TUI

**Your training week in the terminal. Plan it like you edit in Vim.**

A dashboard and workout planner for [Intervals.icu](https://intervals.icu) runners.
Rust, macOS and Linux.

<img src="docs/demo.gif" alt="Browsing weeks, opening a run, comparing and scaling a week, the library and the command palette" width="900">

<sub>Every screenshot shows an invented athlete.</sub>

</div>

## Why

- **The whole block on one screen.** Actual against planned load, distance and time, easy/hard split, fitness, fatigue and Form.
- **Vim all the way.** `hjkl`, `v`, `y`, `p`, `d`, `u`, `.`, `:w`, `:q!`.
- **Plan without fear.** Calendar edits stay in a draft until `:w`, and every change shows what it does to load and Form.
- **Workouts as text.** Edit one or a whole week in `$EDITOR`, then review the before and after.
- **Fast bulk changes.** Scale a week, progress a session, swap weeks or build a training block with deloads.
- **A real run library.** Search, edit many templates at once, and restore what you removed.

## Quick start

Needs Rust 1.89 or newer, Bash, and an API key from Intervals.icu (Settings, Developer Settings).

```sh
git clone https://github.com/hb0nes/rs-intervals-tui
cd rs-intervals-tui
export INTERVALS_API_KEY=...
./intervals-weeks.sh
```

The script builds when needed and pulls updates first. It loads four weeks on either side of today; `./intervals-weeks.sh 2` loads two.

## Look inside a run

<div align="center">
<img src="docs/run.png" alt="Pace and heart rate of an interval session" width="900">
</div>

Pace and heart rate over time with targets on the work laps. Mark two points to measure between them.

## See the effect before you commit

<div align="center">
<img src="docs/scale.png" alt="Scaling a week to 110 percent" width="900">
</div>

Press `>` and each workout shows before and after, with the week's load, easy/hard split and Sunday Form.

## Keys to get going

| key | does |
|---|---|
| `?` | search all shortcuts |
| `h` `j` `k` `l` | move inside a panel |
| `Shift` + `hjkl`, `Tab` | move between panels |
| `Enter` | open the day or run |
| `v` `V` `Space` | select |
| `y` `p` `m` `d` | copy, paste, move, delete |
| `<` `>` | scale down, up |
| `o` `b` `B` `c` | new workout, library, training block, compare weeks |
| `e` | edit in `$EDITOR` |
| `u` `Ctrl-R` `.` | undo, redo, repeat |
| `:` | every command by name |
| `:w` `:q!` | send the draft, quit without sending |

Everything else is in the [guide](docs/guide.md).

## Good to know

- The API key is read from the environment and sent only to intervals.icu.
- Calendar changes wait for `:w`. Library changes are sent once you confirm them, and `S` saves to the library right away.
- Runs only: other sports are left alone.
