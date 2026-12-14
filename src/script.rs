//! The text form of a workout: steps and repeats in Intervals.icu's own notation.

use std::ops::Range;
pub const MAX_REPS: u32 = 99;

use crate::data::{RawStep, Target};

/// How long a step lasts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Size {
    Secs(u32),
    Meters(f64),
}

/// What a step is for, which decides how it scales and adjusts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Role {
    Warmup,
    Cooldown,
    Work,
    Rest,
    Steady,
}

/// One step line. The ranges say where in the line its parts stand.
#[derive(Clone, Debug)]
pub struct Piece {
    pub line: usize,
    pub size: Size,
    pub size_at: Range<usize>,
    pub pace_at: Option<Range<usize>>,
    pub role: Role,
    raw: RawStep,
}

impl Piece {
    pub fn pace(&self) -> Option<&Target> {
        self.raw.pace.as_ref()
    }
}

/// Consecutive steps, repeated or not.
#[derive(Clone, Debug, Default)]
pub struct Block {
    /// Line, place in it and value of the repeat count.
    pub reps: Option<(usize, Range<usize>, u32)>,
    /// From its first line, heading included, to its last.
    pub lines: Range<usize>,
    pub steps: Vec<Piece>,
}

impl Block {
    pub fn count(&self) -> u32 {
        self.reps.as_ref().map_or(1, |r| r.2)
    }
}

/// A workout's lines and what they mean. Edits replace a part of one line, so everything else,
/// known or not, goes back as it came.
#[derive(Clone, Debug)]
pub struct Script {
    pub lines: Vec<String>,
    pub blocks: Vec<Block>,
}

impl Script {
    pub fn parse(text: &str) -> Self {
        let lines = text.split('\n').map(String::from).collect();
        let mut script = Self {
            lines,
            blocks: Vec::new(),
        };
        script.read();
        script
    }

    /// Blocks end at an empty line. A count or a `Warmup` only means something above the
    /// first step of its block, as on the server.
    fn read(&mut self) {
        self.blocks.clear();
        let mut block = Block::default();
        let mut heading: Option<Role> = None;
        for (i, line) in self.lines.iter().enumerate() {
            if line.trim().is_empty() {
                self.blocks.push(std::mem::take(&mut block));
                heading = None;
                continue;
            }
            if block.lines.is_empty() {
                block.lines.start = i;
            }
            block.lines.end = i + 1;
            if is_step(line) {
                if let Ok(mut piece) = piece(i, line) {
                    if let Some(role) = heading.take() {
                        piece.raw.warmup |= role == Role::Warmup;
                        piece.raw.cooldown |= role == Role::Cooldown;
                        if piece.raw.intensity.is_none() {
                            piece.role = role;
                        }
                    }
                    block.steps.push(piece);
                }
            } else if block.steps.is_empty() {
                heading = match line.trim().to_ascii_lowercase().as_str() {
                    "warmup" => Some(Role::Warmup),
                    "cooldown" => Some(Role::Cooldown),
                    _ => heading,
                };
                if block.reps.is_none() {
                    block.reps = words(line).find_map(|(at, word)| {
                        let n = word
                            .strip_suffix('x')?
                            .parse()
                            .ok()
                            .filter(|n| (1..=MAX_REPS).contains(n))?;
                        Some((i, at..at + word.len() - 1, n))
                    });
                }
            }
        }
        self.blocks.push(block);
        self.blocks.retain(|b| !b.steps.is_empty());
        for block in self.blocks.iter_mut().filter(|b| b.reps.is_some()) {
            name_roles(block);
        }
    }

    /// Replaces part of a line.
    fn put(&mut self, line: usize, at: Range<usize>, text: &str) {
        self.lines[line].replace_range(at, text);
        self.read();
    }

    /// Sets a block's repeat count.
    pub fn put_count(&mut self, block: usize, n: u32) {
        if let Some((line, at, _)) = self.blocks[block].reps.clone() {
            self.put(line, at, &n.to_string());
        }
    }

    /// Sets a step's duration, in minutes alone where it was written that way.
    pub fn put_size(&mut self, piece: &Piece, size: Size) {
        let old = &self.lines[piece.line][piece.size_at.clone()];
        let number = old.strip_suffix(['m', 'M']).unwrap_or_default();
        if piece.size == size {
            return;
        }
        let minutes = !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
        let text = match size {
            Size::Secs(secs) if minutes && secs % 60 == 0 => format!("{}m", secs / 60),
            _ => show_size(size),
        };
        self.put(piece.line, piece.size_at.clone(), &text);
    }

    pub fn put_distance(&mut self, piece: &Piece, text: &str) {
        self.put(piece.line, piece.size_at.clone(), text);
    }

    /// Sets a step's pace, also where it had none.
    pub fn put_pace(&mut self, piece: &Piece, text: &str) {
        let line = &self.lines[piece.line];
        let end = piece.size_at.end;
        let (at, text) = match piece.pace_at.clone() {
            None => (end..end, format!(" {text} Pace")),
            Some(at) => {
                let next = line[at.end..].split_whitespace().next();
                let named = next.is_some_and(|word| word.eq_ignore_ascii_case("pace"));
                let unit = if named { "" } else { " Pace" };
                (at, format!("{text}{unit}"))
            }
        };
        self.put(piece.line, at, &text);
    }

    pub fn insert(&mut self, at: usize, lines: &[&str]) {
        let lines = lines.iter().map(|line| line.to_string());
        self.lines.splice(at..at, lines);
        self.read();
    }

    pub fn remove(&mut self, lines: Range<usize>) {
        self.lines.drain(lines);
        self.read();
    }

    /// Removes a block with its heading and the empty line that set it apart.
    pub fn remove_block(&mut self, block: usize) {
        let mut lines = self.blocks[block].lines.clone();
        let empty = |i: usize| self.lines.get(i).is_some_and(|l| l.trim().is_empty());
        if empty(lines.end) {
            lines.end += 1;
        } else if lines.start > 0 && empty(lines.start - 1) {
            lines.start -= 1;
        }
        self.remove(lines);
    }

    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    pub fn steps(&self) -> Vec<RawStep> {
        let mut out = Vec::new();
        for block in &self.blocks {
            let steps = block.steps.iter().map(|p| p.raw.clone());
            if block.reps.is_some() {
                out.push(RawStep {
                    reps: Some(block.count()),
                    steps: steps.collect(),
                    ..RawStep::default()
                });
            } else {
                out.extend(steps);
            }
        }
        out
    }

    /// The first line that can't be read, leaving out those that were already in `before`.
    pub fn problem(&self, before: &str) -> Option<(usize, String)> {
        let mut original = std::collections::HashMap::new();
        for line in before.lines() {
            *original.entry(line).or_insert(0usize) += 1;
        }
        let mut repeat = None;
        let mut steps = false;
        for (i, line) in self.lines.iter().enumerate() {
            if line.trim().is_empty() {
                if let Some(at) = repeat
                    && !steps
                {
                    return Some((at, "Repeat needs a step before the blank line".into()));
                }
                repeat = None;
                steps = false;
            } else if is_step(line) {
                steps = true;
            } else {
                for (_, word) in words(line) {
                    if let Some(n) = word.strip_suffix(['x', 'X', '×'])
                        && n.starts_with(|c: char| c.is_ascii_digit())
                    {
                        if !word.ends_with('x')
                            || !n.parse::<u32>().is_ok_and(|n| (1..=MAX_REPS).contains(&n))
                        {
                            return Some((i, "Use a repeat count from 1x to 99x".into()));
                        }
                        if steps || repeat.replace(i).is_some() {
                            return Some((
                                i,
                                "Start a repeat in its own block after a blank line".into(),
                            ));
                        }
                    }
                }
            }
        }
        if let Some(at) = repeat
            && !steps
        {
            return Some((at, "Repeat needs a step".into()));
        }
        self.lines.iter().enumerate().find_map(|(i, line)| {
            if let Some(n) = original.get_mut(line.as_str())
                && *n > 0
            {
                *n -= 1;
                return None;
            }

            if !is_step(line) {
                return None;
            }
            let parsed = match piece(i, line) {
                Ok(p) => p,
                Err(e) => return Some((i, e)),
            };
            let prefix = &line[line.find(['-', '*']).unwrap() + 1..parsed.size_at.start];
            if let Some((_, w)) = words(prefix).find(|(_, w)| {
                target(w).is_some() || prefix.trim() == *w && w.bytes().all(|b| b.is_ascii_digit())
            }) {
                return Some((i, format!("Unexpected {w} before the duration")));
            }
            let mut previous = "";
            let mut fields = std::collections::HashSet::new();
            let mut tail = words(&line[parsed.size_at.end..]).peekable();
            while let Some((_, word)) = tail.next() {
                if size(word).is_some() || word == "0m" || word == "0s" {
                    return Some((i, format!("Extra duration {word}")));
                }
                if let Some(t) = target(word) {
                    let unit = tail
                        .peek()
                        .map_or(String::new(), |(_, s)| s.to_ascii_lowercase());
                    if t.units.starts_with("secs")
                        && (matches!(unit.as_str(), "hr" | "lthr")
                            || (!word.contains('/') && unit != "pace"))
                    {
                        return Some((i, "Use a pace like 5:30/km".into()));
                    }
                    let field = if unit == "pace" || t.units.starts_with("secs") {
                        "pace"
                    } else if matches!(unit.as_str(), "hr" | "lthr") {
                        "HR"
                    } else {
                        "power"
                    };
                    if !fields.insert(field) {
                        return Some((i, format!("Duplicate {field} target")));
                    }
                }
                if ((word.contains('%')
                    || word.contains(':')
                    || word.starts_with(['z', 'Z'])
                        && word.len() > 1
                        && word.as_bytes()[1].is_ascii_digit())
                    && target(word).is_none())
                    || (matches!(word.to_ascii_lowercase().as_str(), "pace" | "hr" | "lthr")
                        && target(previous).is_none())
                {
                    return Some((i, format!("Invalid target near {word}")));
                }
                previous = word;
            }
            None
        })
    }
}

/// Without `intensity`, the fastest steps of a repeat are the work.
fn name_roles(block: &mut Block) {
    let speed = |p: &Piece| {
        let pace = p.raw.pace.as_ref().filter(|t| t.units == "%pace");
        pace.and_then(|t| t.end.or(t.value))
    };
    let top = block.steps.iter().filter_map(speed).fold(0.0, f64::max);
    for piece in &mut block.steps {
        if piece.role == Role::Steady {
            piece.role = match speed(piece) {
                Some(pace) if pace < top => Role::Rest,
                _ => Role::Work,
            };
        }
    }
}

fn is_step(line: &str) -> bool {
    line.trim_start().starts_with(['-', '*'])
}

/// Words of a line with where they start.
fn words(line: &str) -> impl Iterator<Item = (usize, &str)> {
    line.split_whitespace()
        .map(|word| (word.as_ptr() as usize - line.as_ptr() as usize, word))
}

fn piece(line: usize, text: &str) -> Result<Piece, String> {
    let dash = text.len() - text.trim_start().len() + 1;
    let rest = text.get(dash..).unwrap_or_default();
    let list: Vec<(usize, &str)> = words(rest).map(|(at, w)| (at + dash, w)).collect();
    let is_target = |w: &str| target(w).is_some() && (!w.contains(':') || w.contains('/'));
    let Some((n, size)) = (list.iter().enumerate()).find_map(|(n, (_, w))| Some((n, size(w)?)))
    else {
        let number = |w: &&(usize, &str)| w.1.starts_with(|c: char| c.is_ascii_digit());
        let odd = list.iter().find(|w| number(w) && !is_target(w.1));
        return Err(
            odd.map_or("a step needs a duration, such as 10m".into(), |(_, w)| {
                format!("\"{w}\" isn't a duration")
            }),
        );
    };
    let (at, word) = list[n];
    let mut raw = RawStep::default();
    match size {
        Size::Secs(secs) => raw.duration = Some(f64::from(secs)),
        Size::Meters(meters) => raw.distance = Some(meters),
    }
    let name = text[dash..at].trim();
    raw.text = (!name.is_empty()).then(|| name.into());
    let mut pace_at = None;
    for (i, &(at, word)) in list.iter().enumerate().skip(n + 1) {
        if word.bytes().all(|b| b.is_ascii_digit()) {
            return Err(format!("\"{word}\" has no unit"));
        }
        if let Some(kind) = word.strip_prefix("intensity=") {
            raw.intensity = Some(kind.to_ascii_lowercase());
        }
        let Some(mut target) = target(word) else {
            continue;
        };
        let unit = list
            .get(i + 1)
            .map_or(String::new(), |w| w.1.to_lowercase());
        let pace = target.units.starts_with("secs") || unit == "pace";
        let (field, prefix) = if pace {
            pace_at = Some(at..at + word.len());
            (&mut raw.pace, "pace")
        } else if matches!(unit.as_str(), "hr" | "lthr") {
            (&mut raw.hr, "hr")
        } else {
            (&mut raw.power, "power")
        };
        target.units = match target.units.as_str() {
            "%" => format!("%{prefix}"),
            "zone" => format!("{prefix}_zone"),
            _ => target.units,
        };
        *field = Some(target);
    }
    let role = match raw.intensity.as_deref() {
        Some("warmup") => Role::Warmup,
        Some("cooldown") => Role::Cooldown,
        Some("rest" | "recovery") => Role::Rest,
        Some("interval" | "active") => Role::Work,
        _ => Role::Steady,
    };
    Ok(Piece {
        line,
        size,
        size_at: at..at + word.len(),
        pace_at,
        role,
        raw,
    })
}

/// `11m`, `1m30s`, `1h5m`, `5'30"`, `2km`, `400mtr`, `1mi`. As on the server, `400m` is minutes.
pub fn size(word: &str) -> Option<Size> {
    let word = word.to_ascii_lowercase();
    let distance = |unit: &str, meters: f64| {
        let number = word.strip_suffix(unit)?;
        let plain = number.bytes().all(|b| b.is_ascii_digit() || b == b'.');
        let n: f64 = number
            .parse()
            .ok()
            .filter(|n: &f64| plain && (n * meters).is_finite())?;
        (n * meters >= 1.0).then_some(Size::Meters(n * meters))
    };
    if let Some(size) = distance("km", 1_000.0)
        .or_else(|| distance("mtr", 1.0))
        .or_else(|| distance("mi", 1_609.34))
    {
        return Some(size);
    }
    let (mut total, mut digits, mut last) = (0_u32, String::new(), 4);
    for c in word.chars() {
        let (rank, secs) = match c {
            '0'..='9' => {
                digits.push(c);
                continue;
            }
            'h' => (3, 3_600),
            'm' | '\'' => (2, 60),
            's' | '"' => (1, 1),
            _ => return None,
        };
        if rank >= last {
            return None;
        }
        let n: u32 = digits.parse().ok()?;
        total = total.checked_add(n.checked_mul(secs)?)?;
        last = rank;
        digits.clear();
    }
    // Digits left over are seconds, but a number alone is no duration.
    if !digits.is_empty() && last == 1 {
        return None;
    }
    if !digits.is_empty() && last < 4 {
        total = total.checked_add(digits.parse().ok()?)?;
    }
    (last < 4 && total > 0).then_some(Size::Secs(total))
}

pub fn show_size(size: Size) -> String {
    match size {
        Size::Secs(secs) => {
            let parts = [(secs / 3_600, "h"), (secs / 60 % 60, "m"), (secs % 60, "s")];
            let shown = parts.iter().filter(|(n, _)| *n > 0);
            shown.map(|(n, unit)| format!("{n}{unit}")).collect()
        }
        Size::Meters(m) if m >= 1000. && m.fract() == 0. => format!("{}km", m / 1000.),
        Size::Meters(m) => format!("{m}mtr"),
    }
}

/// `72-76%`, `95%`, `z2`, `z2-z3`, `5:30/km`, `5:30-5:45/km`; what it is a target for comes
/// after it.
pub fn target(word: &str) -> Option<Target> {
    let word = word.to_ascii_lowercase();
    let build = |units: &str, body: &str, read: &dyn Fn(&str) -> Option<f64>| {
        let mut ends = body.splitn(2, '-').map(read);
        let first = ends.next()??;
        let second = match ends.next() {
            Some(end) => Some(end?),
            None => None,
        };
        if second.is_some_and(|last| last < first) && matches!(units, "zone" | "%") {
            return None;
        }
        Some(Target {
            units: units.into(),
            value: second.is_none().then_some(first),
            start: second.map(|_| first),
            end: second,
        })
    };
    let number = |s: &str| {
        let plain = !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit() || b == b'.');
        s.parse::<f64>().ok().filter(|_| plain)
    };
    if let Some(body) = word.strip_suffix('%') {
        if body.ends_with('%') {
            return None;
        }
        return build("%", body, &|s| {
            number(s.strip_suffix('%').unwrap_or(s))
                .filter(|n| n.is_finite() && *n > 0.0 && *n <= 200.0)
        });
    }
    let word = if word.contains(':') && !word.contains('/') {
        format!("{word}/km")
    } else {
        word
    };
    for (suffix, units) in [("/km", "secs/km"), ("/mi", "secs/mi")] {
        if let Some(body) = word.strip_suffix(suffix) {
            if body.ends_with(suffix) {
                return None;
            }
            return build(units, body, &|s| {
                let (m, s) = s.strip_suffix(suffix).unwrap_or(s).split_once(':')?;
                if !m.bytes().all(|b| b.is_ascii_digit())
                    || s.len() != 2
                    || !s.bytes().all(|b| b.is_ascii_digit())
                {
                    return None;
                }
                Some(number(m)? * 60.0 + number(s).filter(|n| *n < 60.)?)
                    .filter(|&secs| secs.is_finite() && secs > 0.0)
            });
        }
    }
    let zone = |s: &str| {
        number(s.strip_prefix('z').unwrap_or(s))
            .filter(|z| z.fract() == 0. && (1.0..=7.0).contains(z))
    };
    word.starts_with('z')
        .then(|| build("zone", &word, &zone))
        .flatten()
}

pub fn show_target(target: &Target) -> String {
    let (prefix, suffix) = match target.units.as_str() {
        "secs/km" => ("", "/km"),
        "secs/mi" => ("", "/mi"),
        "pace_zone" => ("z", ""),
        _ => ("", "%"),
    };
    let end = |n: f64| {
        if target.units.starts_with("secs") {
            format!("{}:{:02}", n as u32 / 60, n as u32 % 60)
        } else {
            format!("{prefix}{}", (n * 10.0).round() / 10.0)
        }
    };
    let ends = [target.start.or(target.value), target.end];
    let shown: Vec<String> = ends.into_iter().flatten().map(end).collect();
    shown.join("-") + suffix
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::data::Zones;

    const EASY: &str = "- 45m normal 71-76% Pace 71% HR";
    pub(crate) const SUB_T: &str = "\nWarmup\n- 11m normal 72-76% Pace 71% HR intensity=warmup\n\n2x\n- 12m 94-96% Pace intensity=interval\n- 2m 1-60% Pace intensity=rest\n\nCooldown\n- 11m normal 72-76% Pace 71% HR intensity=cooldown";

    /// Load, seconds, metres and seconds per zone, as Intervals.icu computed them.
    #[test]
    fn numbers_match_the_server() {
        let z = |list: &[(usize, f64)]| {
            let mut zones = [0.0; 7];
            list.iter().for_each(|&(i, secs)| zones[i - 1] = secs);
            zones
        };
        let zones = Zones {
            threshold: Some(3.125),
            ..Zones::default()
        };
        let sub = |warm, reps, work, pace, rest| {
            format!(
                "\nWarmup\n- {warm}m normal 72-76% Pace 71% HR intensity=warmup\n\n{reps}x\n- {work}m {pace}% Pace intensity=interval\n- {rest} 1-60% Pace intensity=rest\n\nCooldown\n- {warm}m normal 72-76% Pace 71% HR intensity=cooldown"
            )
        };
        let cases: Vec<(String, f64, f64, f64, [f64; 7])> = vec![
            (EASY.into(), 41., 2700., 6201.5625, z(&[(1, 2700.)])),
            (
                "- 70m normal 70-76% Pace 71% HR".into(),
                62.,
                4200.,
                9581.25,
                z(&[(1, 4200.)]),
            ),
            (
                SUB_T.into(),
                54.,
                3000.,
                7556.25,
                z(&[(1, 1560.), (4, 1440.)]),
            ),
            (
                sub(11, 8, 3, "97-100", "1m"),
                55.,
                3240.,
                7942.5,
                z(&[(1, 1800.), (4, 1440.)]),
            ),
            (
                sub(12, 4, 6, "96-99", "1m30s"),
                57.,
                3240.,
                8060.625,
                z(&[(1, 1800.), (4, 1440.)]),
            ),
            (
                sub(12, 4, 6, "93-95", "1m30s"),
                55.,
                3240.,
                7903.125,
                z(&[(1, 1800.), (3, 1440.)]),
            ),
            ("- 40m z2 Pace".into(), 45., 2400., 6195., z(&[(2, 2400.)])),
            (
                "- 40m Z2-Z3 Pace".into(),
                49.,
                2400.,
                6442.5,
                z(&[(2, 2400.)]),
            ),
            ("- 10m z1 Pace".into(), 8., 600., 1307.8125, z(&[(1, 600.)])),
            (
                "- 10m z7 Pace".into(),
                23.,
                600.,
                2195.1562,
                z(&[(7, 600.)]),
            ),
            ("- 5km 75% Pace".into(), 33., 2133., 5000., z(&[(1, 2133.)])),
            ("- 400mtr 95% Pace".into(), 3., 135., 400., z(&[(4, 135.)])),
            ("- 1mi 75% Pace".into(), 11., 687., 1609.34, z(&[(1, 687.)])),
            (
                "- 1h5 75% Pace".into(),
                56.,
                3605.,
                8449.219,
                z(&[(1, 3605.)]),
            ),
            (
                "- 40m 5:30/km Pace".into(),
                63.,
                2400.,
                7272.727,
                z(&[(4, 2400.)]),
            ),
            (
                "- 40m 5:30-5:45/km Pace".into(),
                60.,
                2400.,
                7114.6245,
                z(&[(4, 2400.)]),
            ),
            (
                "- 10m 75% Pace Easy\n- 5m 95% Pace".into(),
                17.,
                900.,
                2296.875,
                z(&[(1, 600.), (4, 300.)]),
            ),
            (
                "- 10m 75% Pace\n- 5m easy".into(),
                9.,
                900.,
                1406.25,
                z(&[(1, 600.)]),
            ),
            (
                "- Press lap 10m 75% Pace 95rpm".into(),
                9.,
                600.,
                1406.25,
                z(&[(1, 600.)]),
            ),
            (
                "Main\n3x go\n- 1m 95% Pace\nnote\n- 1m 60% Pace".into(),
                6.,
                360.,
                871.875,
                z(&[(1, 180.), (4, 180.)]),
            ),
            (
                "3x\n- 1m 95% Pace\n\n- 1m 60% Pace".into(),
                5.,
                240.,
                646.875,
                z(&[(1, 60.), (4, 180.)]),
            ),
            (
                "3x\n\n- 1m 95% Pace".into(),
                2.,
                60.,
                178.125,
                z(&[(4, 60.)]),
            ),
            (
                "Warmup\n- 10m 70% Pace\n2x\n- 1m 95% Pace\n- 1m 60% Pace\nCooldown\n- 5m 70% Pace"
                    .into(),
                14.,
                1020.,
                2259.375,
                z(&[(1, 960.), (4, 60.)]),
            ),
        ];
        for (text, load, secs, meters, want) in cases {
            let m = zones.measure(&Script::parse(&text).steps());
            assert_eq!((m.load, m.secs), (Some(load), secs), "{text}");
            assert!((m.meters - meters).abs() < 0.001, "{text}: {}", m.meters);
            assert_eq!(m.zones, want, "{text}");
        }
        for text in [
            "- 40m z2",
            "- 40m 71% HR",
            "- 10m 75% Pace\n- 5m 80%",
            "- 40m easy jog",
            "rest",
        ] {
            assert_eq!(
                zones.measure(&Script::parse(text).steps()).load,
                None,
                "{text}"
            );
        }
    }

    #[test]
    fn every_line_goes_back_as_it_came() {
        let hills = "Warmup\n- 10m z2\n\n8x\n- 1m z5\n- 2m 1-50%\n\nCooldown\n- 10m z2";
        for text in [EASY, SUB_T, hills, "", "\n\n", "- odd\tline  \r\n 3x ≈ ok "] {
            assert_eq!(Script::parse(text).text(), text);
        }
        let mut script = Script::parse(SUB_T);
        let work = script.blocks[1].steps[0].clone();
        script.put_size(&work, Size::Secs(600));
        assert_eq!(script.blocks[1].count(), 2);
        script.put_count(1, 13);
        assert_eq!(
            script.text(),
            SUB_T.replace("- 12m", "- 10m").replace("2x", "13x")
        );
    }

    #[test]
    fn steps_know_their_role() {
        use Role::*;
        let roles = |text: &str| -> Vec<Role> {
            let blocks = Script::parse(text).blocks;
            blocks
                .iter()
                .flat_map(|b| &b.steps)
                .map(|p| p.role)
                .collect()
        };
        assert_eq!(roles(SUB_T), [Warmup, Work, Rest, Cooldown]);
        assert_eq!(roles(EASY), [Steady]);
        let bare = "warmup\n- 10m 70% Pace\n- 5m 70% Pace\n\n3x\n- 3m 95-97% Pace\n- 1m 1-60% Pace";
        assert_eq!(roles(bare), [Warmup, Steady, Work, Rest]);
    }

    #[test]
    fn pace_variants_and_repeated_invalid_lines() {
        for text in [
            "- 5m 5:30 Pace",
            "- 2km 5:30/km-5:45/km Pace",
            "- 10m 80% Pace 70% HR",
        ] {
            let s = Script::parse(text);
            assert_eq!(s.problem(""), None);
            assert!(s.blocks[0].steps[0].pace().is_some());
        }
        assert_eq!(
            Script::parse("- stretch\n- stretch")
                .problem("- stretch")
                .unwrap()
                .0,
            1
        );
        assert!(Script::parse("2x").problem("2x\n- 3m").is_some());
    }
    #[test]
    fn invalid_targets_and_repeats_are_reported() {
        for text in [
            "2x\n3x\n- 1m",
            "2x 4x\n- 5m",
            "2x\n\n- 1m",
            "- 5m\n4x\n- 10m",
            "- 5m 2m",
            "- 5 10m",
            "- 5m 80% Pace 95% Pace",
            "- 5m 80% HR 85% LTHR",
            "- 10s5",
            "- 10m 5.2:30/km",
            "- 10m 5:3/km",
            "- 10m 5:30/km/km",
            "- 10m 5:20/mi-6:20/km",
            "- 10m 5:99/km",
            "- 10m 70%% Pace",
            "- 10m zz2 Pace",
            "- 10m 101-96% Pace",
            "- 10m z4-z2 Pace",
            "- 0.01mtr 80% Pace",
            "- 10m z9 Pace",
            "- 10m 0% Pace",
            "- 10m 72-xx% Pace",
            "100x\n- 10m",
            "0x\n- 10m",
        ] {
            assert!(Script::parse(text).problem("").is_some(), "{text}");
        }
    }
    #[test]
    fn unreadable_lines_are_named_unless_they_were_there_before() {
        let problem = |text: &str| Script::parse(text).problem("- stretch");
        assert_eq!(problem(SUB_T), None);
        assert_eq!(problem("- stretch"), None);
        let says = |line, text: &str| Some((line, text.to_string()));
        assert_eq!(
            problem("2x\n- 12mm 95% Pace"),
            says(1, "\"12mm\" isn't a duration")
        );
        assert_eq!(
            problem("- 1:30 95% Pace"),
            says(0, "\"1:30\" isn't a duration")
        );
        assert_eq!(problem("- 10m 70 % Pace"), says(0, "\"70\" has no unit"));
        assert_eq!(
            problem("- jog"),
            says(0, "a step needs a duration, such as 10m")
        );
        for (secs, text) in [(90, "1m30s"), (3_900, "1h5m"), (45, "45s"), (720, "12m")] {
            assert_eq!(show_size(Size::Secs(secs)), text);
            assert_eq!(size(text), Some(Size::Secs(secs)));
        }
        assert_eq!(show_size(Size::Meters(2_500.0)), "2.5km");
    }
}
