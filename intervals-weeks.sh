#!/usr/bin/env bash
set -euo pipefail

if [[ "${1:-}" == --help || "${1:-}" == -h ]]; then
  printf 'Usage: intervals-weeks.sh [weeks_each_side: 0–12, default 4]\n'
  exit 0
fi
if (( $# > 1 )) || [[ ! "${1:-4}" =~ ^([0-9]|1[0-2])$ ]]; then
  printf 'Usage: intervals-weeks.sh [weeks_each_side: 0–12, default 4]\n' >&2
  exit 2
fi
: "${INTERVALS_API_KEY:?Set INTERVALS_API_KEY to your Intervals.icu API key}"

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
progress() {
  if [[ -t 2 ]]; then printf 'intervals: %s\n' "$1" >&2; fi
}

progress 'checking for updates...'
# Offline or diverged: warn and run the local copy.
GIT_TERMINAL_PROMPT=0 GIT_SSH_COMMAND='ssh -o BatchMode=yes -o ConnectTimeout=5' git -C "$SCRIPT_DIR" pull --ff-only --quiet ||
  printf 'intervals: git pull failed, running local version\n' >&2
bin="$SCRIPT_DIR/target/debug/intervals-weeks"
for source in "$SCRIPT_DIR"/{Cargo.toml,Cargo.lock,src/*.rs,src/*/*.rs,src/*/*/*.rs,src/*.vim}; do
  if [[ ! -x "$bin" || "$source" -nt "$bin" ]]; then
    progress 'building the updated dashboard...'
    env -u INTERVALS_API_KEY CARGO_TARGET_DIR="$SCRIPT_DIR/target" cargo build --locked --quiet --manifest-path "$SCRIPT_DIR/Cargo.toml"
    break
  fi
done

progress 'loading your weeks...'
color=plain
if [[ -z "${NO_COLOR:-}" && ( -n "${FORCE_COLOR:-}" || ( -t 1 && "${TERM:-}" != dumb ) ) ]]; then color=color; fi

# Keep stdin attached to the terminal; the report travels on fd 3. The display keeps the
# key so opening a day can fetch that run's streams.
{
  "$bin" fetch "${1:-4}" |
    "$bin" display "${COLUMNS:-100}" "$color" 3<&0 <&4 4<&-
} 4<&0
