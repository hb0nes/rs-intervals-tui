//! Making workouts bigger or smaller: scaling, progressing, and names that keep up.

use crate::{
    data::Zones,
    script::{Block, Role, Script, Size, show_size},
    workout::PlanEvent,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Adjustment {
    Warmup(u32),
    Cooldown(u32),
    Reps(i32),
    SetReps(u32),
}

impl Adjustment {
    pub fn parse(command: &str, value: &str) -> Result<Self, &'static str> {
        match command {
            "reps" => {
                let n = value
                    .parse::<i32>()
                    .ok()
                    .filter(|n| n.unsigned_abs() <= crate::script::MAX_REPS && *n != 0)
                    .ok_or("Use reps -1, +1 or a count from 1 to 99")?;
                Ok(if value.starts_with(['+', '-']) {
                    Self::Reps(n)
                } else {
                    Self::SetReps(n as u32)
                })
            }
            "warmup" | "cooldown" => {
                let Some(Size::Secs(n)) =
                    crate::script::size(value).filter(|v| matches!(v, Size::Secs(1..)))
                else {
                    return Err("Give a duration like 10m or 8m30s");
                };
                Ok(if command == "warmup" {
                    Self::Warmup(n)
                } else {
                    Self::Cooldown(n)
                })
            }
            _ => Err("Choose warmup, cooldown or reps"),
        }
    }

    pub fn apply(self, event: &PlanEvent, zones: &Zones) -> PlanEvent {
        change(event, zones, |script, b| {
            let block = script.blocks[b].clone();
            match self {
                Self::Warmup(n) | Self::Cooldown(n) => {
                    let role = if matches!(self, Self::Warmup(_)) {
                        Role::Warmup
                    } else {
                        Role::Cooldown
                    };
                    for piece in block.steps.iter().filter(|p| p.role == role) {
                        script.put_size(piece, Size::Secs(n));
                    }
                }
                Self::Reps(by) if has_work(&block) => {
                    let n = block.count().saturating_add_signed(by);
                    script.put_count(b, n.clamp(1, crate::script::MAX_REPS));
                }
                Self::SetReps(n) if has_work(&block) => script.put_count(b, n),
                _ => {}
            }
        })
    }
}

/// The workout at `percent` of its volume. Paces and rests stay. `shorter` keeps the number of
/// reps and changes their length instead.
pub fn scale(event: &PlanEvent, percent: u32, shorter: bool, zones: &Zones) -> PlanEvent {
    if percent == 100 {
        return event.clone();
    }
    change(event, zones, |script, b| {
        let block = script.blocks[b].clone();
        let repeat = has_work(&block);
        if repeat && !shorter {
            script.put_count(
                b,
                ((block.count() * percent + 50) / 100).clamp(1, crate::script::MAX_REPS),
            );
        }
        for piece in &block.steps {
            let size = match piece.role {
                Role::Rest => continue,
                Role::Work if repeat && !shorter => continue,
                Role::Work if repeat => {
                    let grid = if piece.size.small() { 5 } else { 30 };
                    nearest(piece.size, percent, grid, grid)
                }
                Role::Warmup => nearest(piece.size, percent, 60, 600),
                Role::Cooldown => nearest(piece.size, percent, 60, 480),
                Role::Work | Role::Steady => nearest(piece.size, percent, 300, 300),
            };
            script.put_size(piece, size);
        }
    })
}

/// Progress the main timed step of an easy run or the counts of work sets.
pub fn build(event: &PlanEvent, minutes: u32, reps: u32, zones: &Zones) -> PlanEvent {
    let script = Script::parse(&event.description);
    if script.blocks.iter().any(has_work) {
        return Adjustment::Reps(reps as i32).apply(event, zones);
    }
    if is_recovery(event) || event.metrics.zones[2..].iter().any(|&t| t > 0.) {
        return event.clone();
    }
    let longest = script
        .blocks
        .iter()
        .flat_map(|b| &b.steps)
        .filter(|p| p.role == Role::Steady && matches!(p.size, Size::Secs(_)))
        .max_by_key(|p| p.size.weight());
    let Some(piece) = longest else {
        return event.clone();
    };
    let mut next = script.clone();
    next.put_size(piece, piece.size.plus(minutes as i32, 60, 0.));
    PlanEvent {
        name: follow(&event.name, &script, &next),
        ..event.with_text(next.text(), zones)
    }
}

/// One notch per step up: reps of 4 minutes or less gain a rep, longer ones a minute each, and
/// easy runs 5 minutes.
pub fn progress(event: &PlanEvent, notches: i32, zones: &Zones) -> PlanEvent {
    let script = Script::parse(&event.description);
    let main = script
        .blocks
        .iter()
        .enumerate()
        .max_by_key(|(_, b)| main(b));
    let Some((main, _)) = main.filter(|(_, b)| notches != 0 && self::main(b) > 0) else {
        return event.clone();
    };
    change(event, zones, |script, b| {
        if b != main {
            return;
        }
        let block = script.blocks[b].clone();
        let work = block.steps.iter().filter(|p| p.role == Role::Work);
        let short = |p: &crate::script::Piece| match p.size {
            Size::Secs(secs) => secs <= 240,
            Size::Meters(meters) => meters <= 1_000.0,
        };
        if !has_work(&block) {
            let steady = |p: &&_| matches!(role(p), Role::Work | Role::Steady);
            let longest = block.steps.iter().filter(steady);
            if let Some(piece) = longest.max_by_key(|p| p.size.weight()) {
                script.put_size(piece, piece.size.plus(notches, 300, 1_000.0));
            }
        } else if work.clone().all(short) {
            let n = block.count().saturating_add_signed(notches);
            script.put_count(b, n.clamp(1, crate::script::MAX_REPS));
        } else {
            for piece in work {
                script.put_size(piece, piece.size.plus(notches, 60, 500.0));
            }
        }
    })
}

fn role(piece: &crate::script::Piece) -> Role {
    piece.role
}

/// Recovery runs stay as they are unless asked for.
pub fn is_recovery(event: &PlanEvent) -> bool {
    event.name.to_lowercase().contains("recovery")
}

/// Edits the text block by block and gives the workout the name and numbers that go with it.
fn change(event: &PlanEvent, zones: &Zones, edit: impl Fn(&mut Script, usize)) -> PlanEvent {
    let old = Script::parse(&event.description);
    let mut new = old.clone();
    for block in 0..old.blocks.len() {
        edit(&mut new, block);
    }
    let text = new.text();
    if text == event.description {
        return event.clone();
    }
    PlanEvent {
        name: follow(&event.name, &old, &new),
        ..event.with_text(text, zones)
    }
}

/// A repeat with something to repeat but rests.
fn has_work(block: &Block) -> bool {
    block.reps.is_some() && block.steps.iter().any(|p| p.role == Role::Work)
}

/// How much of the workout a block is, leaving out what surrounds it.
fn main(block: &Block) -> u64 {
    let counts = |role| matches!(role, Role::Work | Role::Steady);
    let steps = block.steps.iter().filter(|p| counts(p.role));
    steps
        .map(|p| p.size.weight())
        .fold(0u64, u64::saturating_add)
        .saturating_mul(u64::from(block.count()))
}

impl Size {
    /// Comparable across times and distances, at five minutes per km.
    fn weight(self) -> u64 {
        match self {
            Self::Secs(secs) => u64::from(secs),
            Self::Meters(meters) => (meters * 0.3) as u64,
        }
    }

    fn small(self) -> bool {
        self.weight() < 60
    }

    fn plus(self, n: i32, secs: i32, meters: f64) -> Self {
        match self {
            Self::Secs(old) => Self::Secs(
                old.saturating_add_signed(n.saturating_mul(secs))
                    .max(60.min(old)),
            ),
            Self::Meters(old) => {
                Self::Meters((old + f64::from(n) * meters).max(100.0_f64.min(old)))
            }
        }
    }
}

/// `percent` of a size on a grid of `grid` seconds, at least `least`, and never past the old
/// size in the wrong direction. Distances go to the nearest 100 m.
fn nearest(size: Size, percent: u32, grid: u32, least: u32) -> Size {
    match size {
        Size::Secs(old) => {
            let scaled = (u64::from(old) * u64::from(percent) + 50 * u64::from(grid))
                / (100 * u64::from(grid))
                * u64::from(grid);
            let scaled = u32::try_from(scaled).unwrap_or(u32::MAX);
            let new = scaled.max(least);
            Size::Secs(if percent < 100 {
                new.min(old)
            } else {
                new.max(old)
            })
        }
        Size::Meters(old) => {
            let scaled = (old * f64::from(percent) / 10_000.0).round() * 100.0;
            let new = scaled.max(100.0);
            Size::Meters(if percent < 100 {
                new.min(old)
            } else {
                new.max(old)
            })
        }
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
    let mut secs = 0u32;
    for block in &script.blocks {
        for step in &block.steps {
            match step.size {
                Size::Secs(n) => secs = secs.checked_add(block.count().checked_mul(n)?)?,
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
pub(crate) mod tests {
    use super::*;

    fn zones() -> Zones {
        Zones {
            threshold: Some(3.125),
            ..Zones::default()
        }
    }

    pub(crate) fn easy(day: u32, name: &str, minutes: u32, pace: &str) -> PlanEvent {
        let text = format!("- {minutes}m normal {pace}% Pace 71% HR");
        crate::draft::tests::event(i64::from(day), day, name).with_text(text, &zones())
    }

    /// Warm-up and cool-down, reps, work, its pace, and the rest.
    pub(crate) fn sub_t(
        day: u32,
        edge: u32,
        (reps, work): (u32, u32),
        pace: &str,
        rest: &str,
    ) -> PlanEvent {
        let name = format!("Sub-T {reps}x{work}m");
        let text = format!(
            "\nWarmup\n- {edge}m normal 72-76% Pace 71% HR intensity=warmup\n\n{reps}x\n- {work}m {pace}% Pace intensity=interval\n- {rest} 1-60% Pace intensity=rest\n\nCooldown\n- {edge}m normal 72-76% Pace 71% HR intensity=cooldown"
        );
        crate::draft::tests::event(i64::from(day), day, &name).with_text(text, &zones())
    }

    /// The week of 2026-12-14 before its deload.
    pub(crate) fn big_week() -> Vec<PlanEvent> {
        vec![
            easy(14, "Recovery 20m", 20, "69-76"),
            sub_t(15, 11, (3, 8), "95-97", "2m"),
            easy(16, "Easy 45m", 45, "71-76"),
            sub_t(17, 12, (4, 6), "96-99", "1m30s"),
            easy(18, "Easy 45m", 45, "71-76"),
            sub_t(19, 11, (8, 3), "97-100", "1m"),
            easy(20, "Easy 75m", 70, "70-76"),
        ]
    }

    #[test]
    fn seventy_percent_is_the_deload_made_by_hand() {
        let week: Vec<PlanEvent> = big_week()
            .iter()
            .map(|e| scale(e, 70, false, &zones()))
            .collect();
        let names: Vec<&str> = week.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Recovery 15m",
                "Sub-T 2x8m",
                "Easy 30m",
                "Sub-T 3x6m",
                "Easy 30m",
                "Sub-T 6x3m",
                "Easy 75m"
            ]
        );
        assert_eq!(week[6].metrics.secs, 3_000.0);
        for (i, day) in [(1, 15), (3, 17), (5, 19)] {
            let text = &week[i].description;
            assert!(text.contains("- 10m normal"), "{day}: {text}");
            assert!(text.contains("- 8m normal"), "{day}: {text}");
        }
        let load: f64 = week.iter().filter_map(|e| e.metrics.load).sum();
        assert_eq!(load, 236.0);
    }

    #[test]
    fn short_steps_and_large_durations_preserve_direction() {
        for old in [1., 50., 99., 125., 175., 1005., 1609.34] {
            for p in [30, 70, 95, 105, 110, 200] {
                let Size::Meters(new) = nearest(Size::Meters(old), p, 5, 5) else {
                    panic!()
                };
                assert!(if p < 100 { new <= old } else { new >= old });
            }
        }
        assert_eq!(Size::Secs(25).plus(-1, 300, 100.), Size::Secs(25));
        assert_eq!(Size::Meters(25.).plus(-1, 300, 100.), Size::Meters(25.));
        assert_eq!(
            nearest(Size::Secs(u32::MAX), 200, 60, 60),
            Size::Secs(u32::MAX)
        );
        assert!(total(&Script::parse("99x\n- 999999m 85% Pace")).is_none());
    }
    #[test]
    fn rounding_never_goes_the_wrong_way() {
        let z = zones();
        let reps = sub_t(1, 12, (4, 6), "96-99", "1m30s");
        let less = scale(&reps, 90, false, &z);
        assert_eq!(less.name, "Sub-T 4x6m", "90% of four reps is four");
        assert!(less.description.contains("- 11m normal"));
        assert_eq!(scale(&reps, 70, true, &z).name, "Sub-T 4x4m");
        assert_eq!(scale(&reps, 75, true, &z).name, "Sub-T 4x4m30s");
        assert_eq!(scale(&reps, 110, true, &z).name, "Sub-T 4x6m30s");
        assert!(scale(&reps, 100, false, &z).same(&reps));
        let short = sub_t(1, 5, (1, 6), "96-99", "1m");
        let less = scale(&short, 50, false, &z);
        assert!(less.same(&short), "nothing left to take away");
        assert_eq!(
            scale(&easy(1, "Easy 12m", 12, "70"), 90, false, &z).name,
            "Easy 10m"
        );
        assert_eq!(
            scale(&easy(1, "Easy 12m", 12, "70"), 110, false, &z).name,
            "Easy 15m"
        );
    }

    #[test]
    fn a_notch_up_follows_the_last_weeks() {
        let z = zones();
        for (from, to) in [((7, 3), "8x3"), ((4, 5), "4x6"), ((2, 11), "2x12")] {
            let next = progress(&sub_t(1, 11, from, "95-97", "1m"), 1, &z);
            assert_eq!(next.name, format!("Sub-T {to}m"));
        }
        let run = easy(1, "Easy 45m", 45, "70-76");
        assert_eq!(progress(&run, 1, &z).name, "Easy 50m");
        assert_eq!(progress(&run, -2, &z).name, "Easy 35m");
        assert!(progress(&run, 0, &z).same(&run));
        let strides = "- 40m 70% Pace\n\n6x\n- 20s 110% Pace\n- 40s 50% Pace";
        let strides = PlanEvent {
            name: "Easy 40m + 6x20s".into(),
            ..run.with_text(strides.into(), &z)
        };
        assert_eq!(
            progress(&strides, 1, &z).name,
            "Easy 45m + 6x20s",
            "the larger part grows"
        );
        assert!(is_recovery(&easy(1, "Recovery 20m", 20, "70")));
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
