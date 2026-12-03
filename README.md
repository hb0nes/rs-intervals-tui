# Intervals.icu TUI

Weekly running dashboard: actual vs. planned load, distance, moving time, and easy/hard minutes, plus daily fitness, fatigue, and Form.

Requires Rust, Bash, and curl on macOS or Linux. Supply your Intervals.icu API key through the `INTERVALS_API_KEY` environment variable, then run `./intervals-weeks.sh`. The default window is four weeks on either side of today; pass `2` for two on either side.

- `j` / `k`: select a week and update all charts.
- `h` / `l` or `Tab` / `Shift-Tab`: cycle panels.
- `Ctrl-D` / `Ctrl-U`: scroll half a page.
- `Enter`: zoom the selected chart; `h` / `l` inspects and pans.
- `q`: return from zoom, or quit from the dashboard.

Easy is Z1–Z2; hard is Z3 and above. The easy/hard target is 75%/25% of zoned minutes. Form is fitness minus fatigue; `~` marks projections.
