use std::collections::{BTreeMap, HashMap};

use anyhow::{Context, Result, ensure};
use chrono::{Datelike, Days, NaiveDate, NaiveDateTime};
use serde::{Deserialize, Serialize};

use crate::{
    api::Api,
    draft::{Changes, Mark},
    script::Script,
    workout::{Metrics, PlanEvent, PlanKey},
};

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Totals {
    pub count: usize,
    pub load: f64,
    pub km: f64,
    pub hours: f64,
    pub easy: f64,
    pub hard: f64,
    /// Some workout's load isn't known, so `load` leaves it out.
    #[serde(default)]
    pub partial: bool,
}

impl Totals {
    pub fn easy_share(&self) -> Option<f64> {
        (self.easy + self.hard > 0.0).then(|| 100.0 * self.easy / (self.easy + self.hard))
    }

    /// The load, with a `+` when it leaves out a workout.
    pub fn show_load(&self) -> String {
        format!("{:.0}{}", self.load, if self.partial { "+" } else { "" })
    }

    pub(crate) fn add(
        &mut self,
        (secs, meters, load): (f64, f64, Option<f64>),
        zones: impl Iterator<Item = (bool, f64)>,
    ) {
        self.count += 1;
        self.load += load.unwrap_or_default();
        self.km += meters / 1_000.0;
        self.hours += secs / 3_600.0;
        for (easy, seconds) in zones {
            if easy {
                self.easy += seconds / 60.0;
            } else {
                self.hard += seconds / 60.0;
            }
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Week {
    pub start: NaiveDate,
    pub actual: Totals,
    pub plan: Totals,
    pub form: Option<Condition>,
    /// The plan here has changes that are not sent yet.
    #[serde(default)]
    pub drafted: bool,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct Condition {
    pub fitness: f64,
    pub fatigue: f64,
    pub projected: bool,
}

impl Condition {
    pub fn form(self) -> f64 {
        self.fitness - self.fatigue
    }
}

/// Pace zones are upper bounds in percent of threshold speed; HR zones are upper bounds in bpm.
#[derive(Clone, Serialize, Deserialize)]
pub struct Zones {
    pub threshold: Option<f64>,
    pub pace: Vec<f64>,
    pub hr: Vec<f64>,
}

impl Default for Zones {
    fn default() -> Self {
        Self {
            threshold: None,
            pace: vec![77.5, 87.7, 94.3, 100.0, 103.4, 111.5, 999.0],
            hr: Vec::new(),
        }
    }
}

fn zone_of(bounds: &[f64], value: f64) -> Option<u8> {
    (!bounds.is_empty()).then(|| {
        bounds
            .iter()
            .position(|&b| value < b)
            .unwrap_or(bounds.len() - 1) as u8
            + 1
    })
}

/// One step with what it adds to the workout.
#[derive(Clone)]
struct Leaf {
    secs: f64,
    meters: f64,
    percent: Option<f64>,
    zone: Option<u8>,
    /// Its target is heart rate or power.
    other: bool,
}

impl Leaf {
    fn bar(&self) -> (f64, u8) {
        (self.secs, self.zone.unwrap_or(0))
    }
}

impl Zones {
    pub fn pace_zone(&self, percent: f64) -> Option<u8> {
        zone_of(&self.pace, percent)
    }

    pub fn speed_zone(&self, speed: f64) -> Option<u8> {
        self.pace_zone(100.0 * speed / self.threshold?)
    }

    pub fn hr_zone(&self, bpm: f64) -> Option<u8> {
        zone_of(&self.hr, bpm)
    }

    pub(crate) fn plan_event(&self, event: &mut Workout) -> Result<PlanEvent> {
        let start = NaiveDateTime::parse_from_str(&event.start_date_local, "%Y-%m-%dT%H:%M:%S")
            .context("Invalid Intervals.icu workout date")?;
        Ok(self.workout(event, start))
    }

    /// A workout from the library, on no day in particular. Its numbers are today's: those
    /// stored with it can be of an older threshold. `None` for other sports.
    pub(crate) fn template(&self, workout: &mut Workout) -> Option<PlanEvent> {
        if !workout.is_run() {
            return None;
        }
        let event = self.workout(workout, NaiveDateTime::default());
        let steps = Script::parse(&event.description).steps();
        Some(if steps.is_empty() {
            event
        } else {
            let metrics = self.measure(&steps);
            PlanEvent { metrics, ..event }
        })
    }

    fn workout(&self, event: &mut Workout, start: NaiveDateTime) -> PlanEvent {
        let mut metrics = Metrics {
            secs: event.moving_time.unwrap_or_default(),
            meters: event.distance.unwrap_or_default(),
            load: event.load,
            ..Metrics::default()
        };
        if let Some(doc) = &event.workout_doc {
            for zone in doc.zones.iter().flatten() {
                let n = zone.id.trim_start_matches('Z').parse::<usize>();
                if let Some(secs) = n
                    .ok()
                    .and_then(|n| metrics.zones.get_mut(n.checked_sub(1)?))
                {
                    *secs += zone.secs;
                }
            }
            let mut leaves = Vec::new();
            self.steps(&doc.steps, 0, &mut metrics.steps, &mut leaves);
            metrics.profile = leaves.iter().map(Leaf::bar).collect();
            if metrics.profile.is_empty() {
                metrics.profile = (1..).zip(metrics.zones).map(|(z, s)| (s, z)).collect();
                metrics.profile.retain(|&(secs, _)| secs > 0.0);
            }
        }
        PlanEvent {
            key: PlanKey::Sent(event.id.as_i64().unwrap_or_default()),
            start,
            sport: event.sport.clone().unwrap_or_else(|| "Run".into()),
            name: event.name.clone().unwrap_or_else(|| "Run".into()),
            description: event.description.take().unwrap_or_default(),
            metrics,
            paired: event.paired_activity_id.is_some(),
            updated: event.updated.take(),
            uid: event
                .rest
                .get("external_id")
                .and_then(|id| id.as_str()?.parse().ok()),
            extra: EXTRA
                .iter()
                .filter_map(|&k| Some((k.into(), event.rest.remove(k)?)))
                .filter(|(_, v): &(String, _)| !v.is_null())
                .collect(),
        }
    }

    /// What Intervals.icu would compute for these steps.
    pub(crate) fn measure(&self, raw: &[RawStep]) -> Metrics {
        let mut metrics = Metrics::default();
        let mut leaves = Vec::new();
        self.steps(raw, 0, &mut metrics.steps, &mut leaves);
        let (mut paced, mut effort) = (0.0, 0.0);
        for leaf in &leaves {
            metrics.secs += leaf.secs;
            metrics.meters += leaf.meters;
            if let Some(percent) = leaf.percent {
                paced += leaf.secs;
                effort += leaf.secs * percent;
            }
            if let Some(z) = leaf
                .zone
                .and_then(|z| metrics.zones.get_mut(z as usize - 1))
            {
                *z += leaf.secs;
            }
        }
        // Power and heart rate count differently there, so a workout with those has no load here.
        if paced > 0.0 && !leaves.iter().any(|l| l.other) {
            let mean = effort / paced;
            metrics.load = Some((paced / 3_600.0 * mean * mean / 100.0).round());
        }
        metrics.profile = leaves.iter().map(Leaf::bar).collect();
        metrics
    }

    /// Percent of threshold speed at both ends of a pace target.
    fn percent(&self, target: &Target) -> Option<[f64; 2]> {
        let first = target.start.or(target.value)?;
        let last = target.end.unwrap_or(first);
        let bound = |zone: f64| self.pace.get(zone as usize - 1).copied();
        let meters = match target.units.as_str() {
            "%pace" => return Some([first, last]),
            // The outer zones have no outer bound; these are the server's.
            "pace_zone" if first >= 1.0 && last >= 1.0 => {
                let low = match first {
                    1.0 => 0.8 * bound(1.0)?,
                    _ => bound(first - 1.0)?,
                };
                let high = if last as usize >= self.pace.len() {
                    1.1 * bound(last - 1.0)?
                } else {
                    bound(last)?
                };
                return Some([low, high]);
            }
            "secs/km" => 1_000.0,
            "secs/mi" => 1_609.34,
            _ => return None,
        };
        let percent = |secs: f64| Some(100.0 * meters / secs / self.threshold?);
        Some([percent(first)?, percent(last)?])
    }

    fn steps(&self, raw: &[RawStep], depth: u8, out: &mut Vec<Step>, leaves: &mut Vec<Leaf>) {
        for step in raw {
            if !step.steps.is_empty() {
                let reps = step.reps.unwrap_or(1).max(1);
                out.push(Step {
                    depth,
                    label: format!("{reps}×"),
                    secs: 0.0,
                    meters: None,
                    pace: None,
                    zone: None,
                    reps: Some(reps),
                });
                let mut once = Vec::new();
                self.steps(&step.steps, depth + 1, out, &mut once);
                for _ in 0..reps {
                    leaves.extend_from_slice(&once);
                }
                continue;
            }
            let pace = step.pace.as_ref().and_then(|t| self.percent(t));
            let percent = pace.map(|[a, b]| (a + b) / 2.0);
            let zone = percent.and_then(|p| self.pace_zone(p));
            let secs = step.duration.filter(|&d| d > 0.0).unwrap_or_else(|| {
                step.distance
                    .zip(self.pace_at(percent.unwrap_or(80.0)))
                    .map_or(0.0, |(m, pace)| (m / 1_000.0 * pace).round())
            });
            let speed = percent.zip(self.threshold).map(|(p, t)| p / 100.0 * t);
            let label = match (step.intensity.as_deref(), step.warmup, step.cooldown) {
                (_, true, _) => "Warmup".into(),
                (_, _, true) => "Cooldown".into(),
                (Some(kind), ..) => {
                    let mut chars = kind.chars();
                    chars.next().map_or_else(String::new, |c| {
                        c.to_uppercase().chain(chars).collect::<String>()
                    })
                }
                _ => step.text.clone().unwrap_or_else(|| "Step".into()),
            };
            out.push(Step {
                depth,
                label,
                secs,
                meters: step.distance,
                pace,
                zone,
                reps: None,
            });
            leaves.push(Leaf {
                secs,
                meters: (step.distance).unwrap_or_else(|| speed.unwrap_or_default() * secs),
                percent,
                zone,
                other: pace.is_none() && (step.hr.is_some() || step.power.is_some()),
            });
        }
    }

    /// Seconds per km at a percentage of threshold speed.
    pub fn pace_at(&self, percent: f64) -> Option<f64> {
        let speed = self.threshold? * percent / 100.0;
        (speed > 0.0).then(|| 1_000.0 / speed)
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub name: String,
    pub secs: f64,
    pub km: f64,
    pub load: Option<f64>,
    /// Seconds spent in each pace zone, in order; zone 0 means unknown.
    pub profile: Vec<(f64, u8)>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Run {
    pub session: Session,
    pub hr: Option<f64>,
    pub max_hr: Option<f64>,
    pub speed: Option<f64>,
    pub gap: Option<f64>,
    pub cadence: Option<f64>,
    pub compliance: Option<f64>,
    /// Server id of the planned workout it was matched to, and that workout's place in the day.
    pub event: Option<i64>,
    pub plan: Option<usize>,
    pub laps: Vec<Lap>,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct Lap {
    pub work: bool,
    pub start: usize,
    pub end: usize,
    pub zone: Option<u8>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub depth: u8,
    pub label: String,
    pub secs: f64,
    pub meters: Option<f64>,
    pub pace: Option<[f64; 2]>,
    pub zone: Option<u8>,
    pub reps: Option<u32>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Planned {
    pub key: PlanKey,
    pub session: Session,
    pub steps: Vec<Step>,
    pub done: bool,
    /// A run has been matched to it, here or outside the loaded days.
    pub locked: bool,
    pub mark: Mark,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Day {
    pub runs: Vec<Run>,
    pub plans: Vec<Planned>,
}

impl Day {
    /// Paired run and plan first, then leftover runs and plans side by side.
    pub fn pairs(&self) -> Vec<(Option<usize>, Option<usize>)> {
        let mut pairs: Vec<_> = self
            .runs
            .iter()
            .enumerate()
            .filter_map(|(i, run)| run.plan.map(|p| (Some(i), Some(p))))
            .collect();
        let runs: Vec<_> = (0..self.runs.len())
            .filter(|&i| self.runs[i].plan.is_none())
            .collect();
        let plans: Vec<_> = (0..self.plans.len())
            .filter(|&i| !self.plans[i].done)
            .collect();
        pairs.extend(
            (0..runs.len().max(plans.len())).map(|k| (runs.get(k).copied(), plans.get(k).copied())),
        );
        pairs
    }

    /// How many planned workouts of the day are the same as this one, itself included,
    /// leaving out deleted ones.
    pub fn copies(&self, plan: usize) -> usize {
        let Session { name, secs, .. } = &self.plans[plan].session;
        self.plans
            .iter()
            .filter(|p| p.session.name == *name && p.session.secs == *secs)
            .filter(|p| p.mark != Mark::Deleted)
            .count()
    }

    pub fn is_rest(&self) -> bool {
        self.runs.is_empty() && self.plans.is_empty()
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Report {
    #[serde(default)]
    pub athlete: String,
    pub weeks: Vec<Week>,
    pub days: Vec<Option<Condition>>,
    pub current: Option<usize>,
    pub today_index: Option<usize>,
    #[serde(default)]
    pub calendar: Vec<Day>,
    #[serde(default)]
    pub zones: Zones,
    /// Every planned run in range, as on the server. `weeks`, `days` and `calendar` derive from it.
    #[serde(default)]
    pub events: Vec<PlanEvent>,
    /// Projected condition for each day after today, also for days with nothing planned.
    #[serde(default)]
    pub forecast: Vec<Option<Condition>>,
}

#[derive(Deserialize)]
struct Zone {
    id: String,
    secs: f64,
}

#[derive(Deserialize)]
struct Doc {
    #[serde(rename = "zoneTimes", default)]
    zones: Option<Vec<Zone>>,
    #[serde(default)]
    steps: Vec<RawStep>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub(crate) struct RawStep {
    pub duration: Option<f64>,
    pub distance: Option<f64>,
    pub reps: Option<u32>,
    #[serde(default)]
    pub steps: Vec<RawStep>,
    pub pace: Option<Target>,
    pub hr: Option<Target>,
    pub power: Option<Target>,
    pub text: Option<String>,
    pub intensity: Option<String>,
    #[serde(default)]
    pub warmup: bool,
    #[serde(default)]
    pub cooldown: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub(crate) struct Target {
    #[serde(default)]
    pub units: String,
    pub value: Option<f64>,
    pub start: Option<f64>,
    pub end: Option<f64>,
}

#[derive(Deserialize)]
pub(crate) struct Workout {
    #[serde(default)]
    id: serde_json::Value,
    /// Empty for workouts in the library.
    #[serde(default)]
    start_date_local: String,
    #[serde(rename = "type")]
    sport: Option<String>,
    name: Option<String>,
    moving_time: Option<f64>,
    distance: Option<f64>,
    #[serde(rename = "icu_training_load")]
    load: Option<f64>,
    pace_zone_times: Option<Vec<f64>>,
    gap_zone_times: Option<Vec<f64>>,
    use_gap_zone_times: Option<bool>,
    workout_doc: Option<Doc>,
    icu_ctl: Option<f64>,
    icu_atl: Option<f64>,
    average_heartrate: Option<f64>,
    max_heartrate: Option<f64>,
    average_speed: Option<f64>,
    gap: Option<f64>,
    average_cadence: Option<f64>,
    compliance: Option<f64>,
    paired_event_id: Option<i64>,
    paired_activity_id: Option<String>,
    description: Option<String>,
    updated: Option<String>,
    #[serde(flatten)]
    rest: BTreeMap<String, serde_json::Value>,
}

/// Event fields a copy or a resend keeps, untouched.
pub const EXTRA: [&str; 5] = ["target", "indoor", "color", "tags", "sub_type"];

impl Workout {
    pub(crate) fn is_workout(&self) -> bool {
        self.rest
            .get("category")
            .and_then(|v| v.as_str())
            .is_none_or(|v| v == "WORKOUT")
    }
    pub(crate) fn day(&self) -> Result<NaiveDate> {
        NaiveDate::parse_from_str(
            self.start_date_local.get(..10).unwrap_or_default(),
            "%Y-%m-%d",
        )
        .context("Invalid Intervals.icu workout date")
    }

    fn is_run(&self) -> bool {
        matches!(
            self.sport.as_deref(),
            Some("Run" | "VirtualRun" | "TrailRun")
        )
    }

    fn id(&self) -> String {
        match &self.id {
            serde_json::Value::String(id) => id.clone(),
            serde_json::Value::Null => String::new(),
            other => other.to_string(),
        }
    }

    fn session(&self, profile: Vec<(f64, u8)>) -> Session {
        Session {
            id: self.id(),
            name: self.name.clone().unwrap_or_else(|| "Run".into()),
            secs: self.moving_time.unwrap_or_default(),
            km: self.distance.unwrap_or_default() / 1_000.0,
            load: self.load,
            profile,
        }
    }
}

#[derive(Deserialize)]
struct Wellness {
    id: String,
    ctl: Option<f64>,
    atl: Option<f64>,
}

#[derive(Deserialize)]
struct Athlete {
    id: String,
    #[serde(rename = "sportSettings", default)]
    sports: Vec<Sport>,
}

#[derive(Deserialize)]
struct Sport {
    #[serde(default)]
    types: Vec<String>,
    threshold_pace: Option<f64>,
    pace_zones: Option<Vec<f64>>,
    hr_zones: Option<Vec<f64>>,
}

#[derive(Deserialize)]
struct Intervals {
    id: String,
    #[serde(default)]
    icu_intervals: Vec<Interval>,
}

#[derive(Deserialize)]
struct Interval {
    #[serde(rename = "type")]
    kind: Option<String>,
    start_index: usize,
    end_index: usize,
    moving_time: Option<f64>,
    zone: Option<u8>,
    average_speed: Option<f64>,
}

impl Report {
    pub fn window(&self, start: usize, len: usize) -> Self {
        fn rebase(index: Option<usize>, start: usize, len: usize) -> Option<usize> {
            index?.checked_sub(start).filter(|&i| i < len)
        }
        Self {
            athlete: self.athlete.clone(),
            weeks: self.weeks[start..start + len].to_vec(),
            days: self.days[7 * start..7 * (start + len)].to_vec(),
            current: rebase(self.current, start, len),
            today_index: rebase(self.today_index, 7 * start, 7 * len),
            calendar: self.calendar[7 * start..7 * (start + len)].to_vec(),
            zones: self.zones.clone(),
            events: Vec::new(),
            forecast: Vec::new(),
        }
    }

    pub fn date(&self, day: usize) -> NaiveDate {
        self.weeks[0].start + Days::new(day as u64)
    }

    pub fn load(api: &Api, today: NaiveDate, n: usize) -> Result<Self> {
        let mut report = Self::empty(today, n);
        let first = report.weeks[0].start;
        let last = first + Days::new(report.days.len() as u64 - 1);
        let dates = format!("oldest={first}&newest={last}");
        let athlete: Athlete = api.get("athlete/0")?;
        crate::journal::check_athlete(&athlete.id)?;
        report.athlete = athlete.id;
        if let Some(run) = athlete
            .sports
            .into_iter()
            .find(|s| s.types.iter().any(|t| t == "Run"))
        {
            report.zones.threshold = run.threshold_pace;
            report.zones.pace = run.pace_zones.unwrap_or(report.zones.pace);
            report.zones.hr = run.hr_zones.unwrap_or_default();
        }
        let activities: Vec<Workout> = api.get(&format!("athlete/0/activities?{dates}"))?;
        let ids: Vec<_> = activities
            .iter()
            .filter(|w| w.is_run())
            .map(Workout::id)
            .filter(|id| !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric()))
            .collect();
        let mut laps = Vec::new();
        for chunk in ids.chunks(40) {
            laps.extend(api.get::<Vec<Intervals>>(&format!(
                "athlete/0/activities/{}?intervals=true",
                chunk.join(",")
            ))?);
        }
        report.fill(
            today,
            activities,
            api.get(&format!("athlete/0/events?{dates}&category=WORKOUT"))?,
            api.get(&format!("athlete/0/wellness?{dates}"))?,
            laps,
        )?;
        Ok(report)
    }

    pub fn empty(today: NaiveDate, n: usize) -> Self {
        let first = today - Days::new(today.weekday().num_days_from_monday() as u64 + 7 * n as u64);
        Self {
            athlete: String::new(),
            current: Some(n),
            today_index: Some(7 * n + today.weekday().num_days_from_monday() as usize),
            weeks: (0..2 * n + 1)
                .map(|i| Week {
                    start: first + Days::new(7 * i as u64),
                    actual: Totals::default(),
                    plan: Totals::default(),
                    form: None,
                    drafted: false,
                })
                .collect(),
            days: vec![None; 7 * (2 * n + 1)],
            calendar: vec![Day::default(); 7 * (2 * n + 1)],
            zones: Zones::default(),
            events: Vec::new(),
            forecast: vec![None; 7 * (2 * n + 1)],
        }
    }

    fn fill(
        &mut self,
        today: NaiveDate,
        activities: Vec<Workout>,
        mut events: Vec<Workout>,
        wellness: Vec<Wellness>,
        intervals: Vec<Intervals>,
    ) -> Result<()> {
        let first = self.weeks[0].start;
        let len = self.days.len();
        let day_index = |day: NaiveDate| {
            usize::try_from((day - first).num_days())
                .ok()
                .filter(|&i| i < len)
        };
        let mut laps: HashMap<_, _> = intervals
            .into_iter()
            .map(|i| (i.id, i.icu_intervals))
            .collect();
        for act in activities.iter().filter(|w| w.is_run()) {
            let day = act.day()?;
            let Some(i) = day_index(day).filter(|_| day <= today) else {
                continue;
            };
            let laps: Vec<_> = laps
                .remove(&act.id())
                .unwrap_or_default()
                .into_iter()
                .filter(|lap| lap.end_index > lap.start_index + 4)
                .map(|lap| {
                    let zone = lap
                        .zone
                        .filter(|&z| z > 0)
                        .or_else(|| self.zones.speed_zone(lap.average_speed?));
                    let secs = lap
                        .moving_time
                        .unwrap_or((lap.end_index - lap.start_index) as f64);
                    (
                        Lap {
                            work: lap.kind.as_deref() != Some("RECOVERY"),
                            start: lap.start_index,
                            end: lap.end_index,
                            zone,
                        },
                        secs,
                    )
                })
                .collect();
            let profile = if laps.is_empty() {
                let zone = act.average_speed.and_then(|s| self.zones.speed_zone(s));
                vec![(act.moving_time.unwrap_or_default(), zone.unwrap_or(0))]
            } else {
                laps.iter()
                    .map(|(lap, secs)| (*secs, lap.zone.unwrap_or(0)))
                    .collect()
            };
            // Each lap counts by its average zone, as the plan counts each step. Per-second
            // zone times would count every surge past the Z2 bound; they are only the fallback.
            let totals = &mut self.weeks[i / 7].actual;
            let size = (
                act.moving_time.unwrap_or_default(),
                act.distance.unwrap_or_default(),
                act.load,
            );
            totals.partial |= act.load.is_none();
            if profile.iter().all(|&(_, zone)| zone > 0) {
                totals.add(size, profile.iter().map(|&(secs, zone)| (zone <= 2, secs)));
            } else {
                let zones = if act.use_gap_zone_times.unwrap_or(false) {
                    act.gap_zone_times.as_ref().or(act.pace_zone_times.as_ref())
                } else {
                    act.pace_zone_times.as_ref()
                };
                let seconds = zones.into_iter().flatten().enumerate();
                totals.add(size, seconds.map(|(zone, &s)| (zone < 2, s)));
            }
            self.calendar[i].runs.push(Run {
                session: act.session(profile),
                hr: act.average_heartrate,
                max_hr: act.max_heartrate,
                speed: act.average_speed,
                gap: act.gap,
                cadence: act.average_cadence.map(|c| 2.0 * c),
                compliance: act.compliance,
                event: act.paired_event_id,
                plan: None,
                laps: laps.into_iter().map(|(lap, _)| lap).collect(),
            });
        }
        events.sort_by(|a, b| {
            (&a.start_date_local, a.paired_activity_id.is_none())
                .cmp(&(&b.start_date_local, b.paired_activity_id.is_none()))
        });
        for event in &mut events {
            let day = event.day()?;
            let Some(i) = day_index(day) else { continue };
            if let (Some(fitness), Some(fatigue)) = (event.icu_ctl, event.icu_atl)
                && day > today
            {
                let condition = Condition {
                    fitness,
                    fatigue,
                    projected: true,
                };
                self.days[i] = Some(condition);
                self.forecast[i] = Some(condition);
            }
            if event.is_run() {
                let planned = self.zones.plan_event(event)?;
                self.events.push(planned);
            }
        }
        for w in wellness {
            let day = NaiveDate::parse_from_str(&w.id, "%Y-%m-%d")
                .context("Invalid Intervals.icu wellness date")?;
            if let (Some(i), Some(fitness), Some(fatigue)) = (day_index(day), w.ctl, w.atl) {
                let condition = Condition {
                    fitness,
                    fatigue,
                    projected: day > today,
                };
                if day <= today {
                    self.days[i] = Some(condition);
                } else {
                    self.forecast[i] = Some(condition);
                }
            }
        }
        *self = self.drafted(&Changes::new());
        Ok(())
    }

    pub fn day_index(&self, date: NaiveDate) -> Option<usize> {
        usize::try_from((date - self.weeks[0].start).num_days())
            .ok()
            .filter(|&i| i < self.days.len())
    }

    /// This report with the plan as `changes` would leave it. Deleted workouts stay on their
    /// day, marked, but count for nothing.
    pub fn drafted(&self, changes: &Changes) -> Self {
        let mut out = self.clone();
        for week in &mut out.weeks {
            week.plan = Totals::default();
            week.drafted = false;
        }
        for day in &mut out.calendar {
            day.plans.clear();
        }
        // Load the draft adds to each day, for the effect on fitness and fatigue.
        let mut extra = vec![0.0; self.days.len()];
        for event in &self.events {
            if let Some(i) = self.day_index(event.day()) {
                extra[i] -= event.metrics.load.unwrap_or_default();
            }
        }
        let mut plans: Vec<(&PlanEvent, Mark)> = self
            .events
            .iter()
            .filter(|e| !changes.contains_key(&e.key))
            .map(|e| (e, Mark::None))
            .chain(
                changes
                    .values()
                    .filter_map(|c| Some((c.shown()?, c.mark()))),
            )
            .collect();
        plans.sort_by_key(|(e, _)| (e.start, !e.paired, e.key));
        for base in changes.values().filter_map(|c| c.base.as_ref()) {
            if let Some(i) = self.day_index(base.day()) {
                out.weeks[i / 7].drafted = true;
            }
        }
        for (event, mark) in plans {
            let Some(i) = self.day_index(event.day()) else {
                continue;
            };
            let m = &event.metrics;
            let week = &mut out.weeks[i / 7];
            week.drafted |= mark != Mark::None;
            if mark != Mark::Deleted {
                extra[i] += m.load.unwrap_or_default();
                let zones = m.zones.iter().enumerate().map(|(z, &secs)| (z < 2, secs));
                week.plan.add((m.secs, m.meters, m.load), zones);
                week.plan.partial |= m.load.is_none();
            }
            out.calendar[i].plans.push(Planned {
                key: event.key,
                session: Session {
                    id: String::new(),
                    name: event.name.clone(),
                    secs: m.secs,
                    km: m.meters / 1_000.0,
                    load: m.load,
                    profile: m.profile.clone(),
                },
                steps: m.steps.clone(),
                done: false,
                locked: event.paired,
                mark,
            });
        }
        for day in &mut out.calendar {
            for run in &mut day.runs {
                let key = run.event.map(PlanKey::Sent);
                run.plan = day.plans.iter().position(|p| Some(p.key) == key);
                if let Some(p) = run.plan {
                    day.plans[p].done = true;
                    day.plans[p].locked = true;
                }
            }
        }
        // A day's load moves fitness and fatigue toward itself over 42 and 7 days. The server's
        // own projection covers the plan it knows; the draft adds the rest. What was planned for
        // days gone by, or for today once there is a run, no longer counts.
        let today = self.today_index.unwrap_or(0);
        let (mut fitness, mut fatigue) = (0.0, 0.0);
        for i in today..out.days.len() {
            let load = if i == today && !out.calendar[i].runs.is_empty() {
                0.0
            } else {
                extra[i]
            };
            fitness += (load - fitness) * (1.0 - (-1.0_f64 / 42.0).exp());
            fatigue += (load - fatigue) * (1.0 - (-1.0_f64 / 7.0).exp());
            let planned = out.calendar[i]
                .plans
                .iter()
                .any(|p| p.mark != Mark::Deleted);
            let forecast = self.forecast.get(i).copied().flatten();
            out.days[i] = self.days[i]
                .or(forecast.filter(|_| planned))
                .map(|c| Condition {
                    fitness: c.fitness + fitness,
                    fatigue: c.fatigue + fatigue,
                    ..c
                });
            if let Some(Some(c)) = out.forecast.get_mut(i) {
                c.fitness += fitness;
                c.fatigue += fatigue;
            }
        }
        for (week, days) in out.weeks.iter_mut().zip(out.days.as_chunks::<7>().0) {
            week.form = days.iter().rev().find_map(|&day| day);
        }
        out
    }
}

/// One activity's samples; `None` marks a gap in that channel.
#[derive(Clone, Default)]
pub struct Streams {
    pub time: Vec<f64>,
    pub hr: Vec<Option<f64>>,
    pub speed: Vec<Option<f64>>,
    pub distance: Vec<Option<f64>>,
    pub cadence: Vec<Option<f64>>,
}

#[derive(Deserialize)]
pub(crate) struct RawStream {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    data: Vec<Option<f64>>,
}

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Stats {
    pub secs: f64,
    pub meters: f64,
    pub hr: Option<[f64; 3]>,
    pub best: Option<f64>,
    pub cadence: Option<f64>,
}

impl Stats {
    /// Seconds per km over the whole range.
    pub fn pace(&self) -> Option<f64> {
        (self.meters > 0.0).then(|| self.secs / self.meters * 1_000.0)
    }
}

impl Streams {
    pub fn load(api: &Api, id: &str) -> Result<Self> {
        ensure!(
            !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric()),
            "Invalid activity id"
        );
        let raw: Vec<RawStream> = api.get(&format!(
            "activity/{id}/streams?types=time,heartrate,velocity_smooth,distance,cadence"
        ))?;
        Self::from_raw(raw)
    }

    pub(crate) fn from_raw(raw: Vec<RawStream>) -> Result<Self> {
        let mut streams: HashMap<_, _> = raw.into_iter().map(|s| (s.kind, s.data)).collect();
        let time: Vec<f64> = streams
            .remove("time")
            .context("Activity has no time stream")?
            .into_iter()
            .map(Option::unwrap_or_default)
            .collect();
        let len = time.len();
        ensure!(len > 1, "Activity has no samples");
        let mut take = |kind: &str| {
            let mut data = streams.remove(kind).unwrap_or_default();
            data.resize(len, None);
            data
        };
        Ok(Self {
            hr: take("heartrate"),
            speed: take("velocity_smooth"),
            distance: take("distance"),
            cadence: take("cadence")
                .into_iter()
                .map(|c| c.map(|c| 2.0 * c))
                .collect(),
            time,
        })
    }

    pub fn len(&self) -> usize {
        self.time.len()
    }

    /// Time and distance from `start` to `end`; averages over the samples in between, as
    /// Intervals.icu laps end where the next one starts.
    pub fn stats(&self, start: usize, end: usize) -> Stats {
        let last = self.len() - 1;
        let (start, end) = (start.min(end).min(last), start.max(end).min(last));
        let range = start..end.max(start + 1);
        let at = |data: &[Option<f64>], i: usize| data.get(i).copied().flatten();
        let first_distance = (start..=end).find_map(|i| at(&self.distance, i));
        let last_distance = (start..=end).rev().find_map(|i| at(&self.distance, i));
        let hr: Vec<f64> = self.hr[range.clone()]
            .iter()
            .flatten()
            .copied()
            .filter(|&h| h > 0.0)
            .collect();
        let cadence: Vec<f64> = self.cadence[range.clone()]
            .iter()
            .flatten()
            .copied()
            .filter(|&c| c > 0.0)
            .collect();
        let mean = |v: &[f64]| (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64);
        Stats {
            secs: self.time[end] - self.time[start],
            meters: last_distance
                .zip(first_distance)
                .map_or(0.0, |(b, a)| b - a),
            hr: mean(&hr).map(|avg| {
                [
                    avg,
                    hr.iter().copied().fold(f64::INFINITY, f64::min),
                    hr.iter().copied().fold(0.0, f64::max),
                ]
            }),
            best: self.speed[range]
                .iter()
                .flatten()
                .copied()
                .fold(None, |best: Option<f64>, s| {
                    Some(best.map_or(s, |b| b.max(s)))
                })
                .filter(|&s| s > 0.0)
                .map(|s| 1_000.0 / s),
            cadence: mean(&cadence),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn aggregates_zones_and_keeps_actual_and_projected_form_separate() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 3).unwrap();
        let actual = json!({"start_date_local":"2026-12-02T09:00:00", "type":"Run", "distance":5000.0,
            "moving_time":1800, "icu_training_load":40, "use_gap_zone_times":true, "gap_zone_times":[600,750,450]});
        let plan = json!({"start_date_local":"2026-12-04T09:00:00", "type":"Run", "name":"Intervals", "moving_time":2400,
            "workout_doc":{"zoneTimes":[{"id":"Z4","secs":600},{"id":"Z1","secs":1800}]}, "icu_ctl":30,"icu_atl":42});
        let mut report = Report::empty(today, 1);
        report.fill(today, serde_json::from_value(json!([actual])).unwrap(), serde_json::from_value(json!([plan, plan])).unwrap(),
            serde_json::from_value(json!([{"id":"2026-12-03","ctl":30,"atl":39},{"id":"2026-12-04","ctl":27,"atl":26}])).unwrap(), Vec::new()).unwrap();
        let w = &report.weeks[1];
        assert_eq!(w.actual.km, 5.0);
        assert_eq!(w.actual.hours, 0.5);
        assert_eq!(w.actual.easy_share(), Some(75.0));
        assert_eq!(w.plan.count, 2, "duplicates count, as on Intervals.icu");
        assert_eq!(w.plan.easy_share(), Some(75.0));
        assert_eq!(w.form.unwrap().form(), -12.0);
        assert!(w.form.unwrap().projected);
        assert!(!report.days[10].unwrap().projected);
        assert!(report.weeks[2].form.is_none());
        assert_eq!(report.calendar[11].plans.len(), 2);
        assert_eq!(report.calendar[11].copies(0), 2);
        assert_eq!(report.calendar[9].runs[0].session.km, 5.0);
    }

    pub(crate) fn sub_t() -> serde_json::Value {
        json!({"id":163047593, "start_date_local":"2026-12-03T00:00:00", "type":"Run", "name":"Sub-T 4x5m",
            "moving_time":2880, "distance":6920.6, "icu_training_load":47, "paired_activity_id":"i217772515",
            "workout_doc":{"steps":[
                {"pace":{"start":72,"end":76,"units":"%pace"},"warmup":true,"duration":660,"intensity":"warmup"},
                {"reps":4,"text":"4x","steps":[
                    {"pace":{"start":92,"end":93,"units":"%pace"},"duration":300,"intensity":"interval"},
                    {"pace":{"start":1,"end":60,"units":"%pace"},"duration":90,"intensity":"rest"}]},
                {"pace":{"start":72,"end":76,"units":"%pace"},"cooldown":true,"duration":660,"intensity":"cooldown"}],
                "zoneTimes":[{"id":"Z1","secs":1680},{"id":"Z3","secs":1200}]}})
    }

    #[test]
    fn pairs_runs_with_plans_and_expands_steps_and_laps() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 3).unwrap();
        let run = json!({"id":"i217772515", "start_date_local":"2026-12-03T12:40:11", "type":"Run", "name":"Sub-T 4x5m",
            "moving_time":2729, "distance":7181.6, "icu_training_load":54, "average_heartrate":147, "average_speed":2.631,
            "average_cadence":80, "compliance":114.9, "paired_event_id":163047593,
            "use_gap_zone_times":true, "gap_zone_times":[400,200,450]});
        let unpaired = json!({"id":"i1", "start_date_local":"2026-12-01T08:00:00", "type":"Run", "moving_time":1800, "distance":5000});
        let plan = json!({"id":1, "start_date_local":"2026-12-01T00:00:00", "type":"Run", "name":"Easy 40m", "moving_time":2400});
        let laps = json!([{"id":"i217772515","icu_intervals":[
            {"type":"WORK","start_index":0,"end_index":661,"moving_time":661,"zone":2},
            {"type":"WORK","start_index":661,"end_index":960,"moving_time":299,"zone":3},
            {"type":"RECOVERY","start_index":960,"end_index":1050,"moving_time":90,"zone":1},
            {"type":"RECOVERY","start_index":2730,"end_index":2731,"moving_time":1,"zone":2}]}]);
        let mut report = Report::empty(today, 0);
        report.zones.threshold = Some(3.125);
        report
            .fill(
                today,
                serde_json::from_value(json!([run, unpaired])).unwrap(),
                serde_json::from_value(json!([sub_t(), plan])).unwrap(),
                Vec::new(),
                serde_json::from_value(laps).unwrap(),
            )
            .unwrap();
        let day = &report.calendar[3];
        assert_eq!(day.pairs(), [(Some(0), Some(0))]);
        let r = &day.runs[0];
        assert_eq!((r.cadence, r.laps.len()), (Some(160.0), 3));
        assert_eq!(r.session.profile, [(661.0, 2), (299.0, 3), (90.0, 1)]);
        assert!(!r.laps[2].work);
        let week = &report.weeks[0].actual;
        assert_eq!(
            (week.easy * 60.0, week.hard * 60.0),
            (751.0, 299.0),
            "laps count by their zone, not the per-second zone times"
        );
        let p = &day.plans[0];
        assert!(p.done);
        let labels: Vec<_> = p
            .steps
            .iter()
            .map(|s| (s.depth, s.label.as_str()))
            .collect();
        assert_eq!(
            labels,
            [
                (0, "Warmup"),
                (0, "4×"),
                (1, "Interval"),
                (1, "Rest"),
                (0, "Cooldown")
            ]
        );
        assert_eq!(p.session.profile.len(), 10);
        assert_eq!(p.session.profile[1], (300.0, 3));
        assert_eq!(p.steps[0].zone, Some(1));
        let monday = &report.calendar[1];
        assert_eq!(monday.pairs(), [(Some(0), Some(0))]);
        assert!(monday.runs[0].plan.is_none());
    }

    pub(crate) fn filled(
        acts: serde_json::Value,
        events: serde_json::Value,
        laps: serde_json::Value,
    ) -> Report {
        let today = NaiveDate::from_ymd_opt(2026, 12, 3).unwrap();
        let mut report = Report::empty(today, 0);
        report.zones.threshold = Some(3.125);
        report.zones.hr = vec![142.0, 151.0, 159.0, 168.0, 173.0, 178.0, 185.0];
        report
            .fill(
                today,
                serde_json::from_value(acts).unwrap(),
                serde_json::from_value(events).unwrap(),
                Vec::new(),
                serde_json::from_value(laps).unwrap(),
            )
            .unwrap();
        report
    }

    #[test]
    fn a_draft_moves_totals_and_form_by_the_difference() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 3).unwrap();
        let plan = |id: i64, day: &str, load: f64, ctl: f64, atl: f64| {
            json!({"id":id, "start_date_local":format!("2026-12-{day}T00:00:00"), "type":"Run",
                "name":"Easy", "moving_time":3000, "icu_training_load":load, "icu_ctl":ctl, "icu_atl":atl,
                "workout_doc":{"zoneTimes":[{"id":"Z1","secs":3000}]}})
        };
        // What the server projects with 43 on Friday and 27 on Saturday.
        let decay = |c: f64, load: f64, n: f64| c + (load - c) * (1.0 - (-1.0 / n).exp());
        let (f4, a4) = (decay(30.0, 43.0, 42.0), decay(40.0, 43.0, 7.0));
        let (f5, a5) = (decay(f4, 27.0, 42.0), decay(a4, 27.0, 7.0));
        let mut report = Report::empty(today, 1);
        report
            .fill(
                today,
                Vec::new(),
                serde_json::from_value(json!([
                    plan(4, "04", 43.0, f4, a4),
                    plan(5, "05", 27.0, f5, a5)
                ]))
                .unwrap(),
                serde_json::from_value(json!([{"id":"2026-12-03","ctl":30,"atl":40},
                    {"id":"2026-12-08","ctl":20,"atl":10}]))
                .unwrap(),
                Vec::new(),
            )
            .unwrap();
        let mut draft = crate::draft::Draft::default();
        let at = crate::draft::At {
            date: today,
            pair: 0,
        };
        draft.apply(at, &report.events, [(PlanKey::Sent(4), None)]);
        let drafted = report.drafted(&draft.changes);
        let week = &drafted.weeks[1];
        assert_eq!(
            (week.plan.load, week.plan.count, week.plan.easy),
            (27.0, 1, 50.0)
        );
        assert!(week.drafted && !drafted.weeks[0].drafted);
        assert_eq!(drafted.calendar[11].plans[0].mark, Mark::Deleted);
        let (f, a) = (decay(30.0, 0.0, 42.0), decay(40.0, 0.0, 7.0));
        let form = drafted.weeks[1].form.unwrap();
        assert!((form.fitness - decay(f, 27.0, 42.0)).abs() < 1e-9);
        assert!((form.fatigue - decay(a, 27.0, 7.0)).abs() < 1e-9);

        // A workout on an empty day brings that day's projection out.
        assert!(report.days[15].is_none());
        let moved = PlanEvent {
            start: NaiveDate::from_ymd_opt(2026, 12, 8).unwrap().into(),
            ..report.events[0].clone()
        };
        draft.apply(at, &report.events, [(moved.key, Some(moved))]);
        let drafted = report.drafted(&draft.changes);
        assert!(drafted.days[15].unwrap().projected && drafted.weeks[0].form.is_none());
        assert!(drafted.weeks[1].drafted && drafted.weeks[2].drafted);
        assert_eq!(drafted.weeks[2].plan.load, 43.0);
        draft.undo();
        draft.undo();
        let plain = serde_json::to_string(&report).unwrap();
        assert_eq!(
            serde_json::to_string(&report.drafted(&draft.changes)).unwrap(),
            plain
        );
    }

    #[test]
    fn range_stats_use_same_samples_for_laps_and_marks() {
        let raw = json!([
            {"type":"time","data":[0,1,2,3,4,5]},
            {"type":"heartrate","data":[120,130,null,150,160,170]},
            {"type":"velocity_smooth","data":[2.0,2.5,3.0,4.0,3.0,2.0]},
            {"type":"distance","data":[0,2.5,5.5,9.5,12.5,14.5]},
            {"type":"cadence","data":[80,82,84,0,86,88]}]);
        let streams = Streams::from_raw(serde_json::from_value(raw).unwrap()).unwrap();
        let s = streams.stats(4, 1);
        assert_eq!((s.secs, s.meters), (3.0, 10.0));
        assert_eq!(s.hr, Some([140., 130., 150.]));
        assert_eq!(s.best, Some(250.0));
        assert_eq!(s.cadence, Some(166.));
        assert_eq!(s.pace(), Some(300.0));
        assert_eq!(streams.stats(9, 99).secs, 0.0);
    }
}
