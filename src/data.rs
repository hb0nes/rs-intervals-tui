use std::{
    collections::HashSet,
    env,
    io::Write,
    process::{Command, Stdio},
};

use anyhow::{Context, Result, ensure};
use chrono::{Datelike, Days, NaiveDate};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Totals {
    pub count: usize,
    pub load: f64,
    pub km: f64,
    pub hours: f64,
    pub easy: f64,
    pub hard: f64,
}

impl Totals {
    pub fn easy_share(&self) -> Option<f64> {
        (self.easy + self.hard > 0.0).then(|| 100.0 * self.easy / (self.easy + self.hard))
    }

    fn add(&mut self, run: &Workout, zones: impl Iterator<Item = (bool, f64)>) {
        self.count += 1;
        self.load += run.load.unwrap_or_default();
        self.km += run.distance.unwrap_or_default() / 1_000.0;
        self.hours += run.moving_time.unwrap_or_default() / 3_600.0;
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

#[derive(Serialize, Deserialize)]
pub struct Report {
    pub weeks: Vec<Week>,
    pub days: Vec<Option<Condition>>,
    pub current: Option<usize>,
    pub today_index: Option<usize>,
}

#[derive(Deserialize)]
struct Zone {
    id: String,
    secs: f64,
}

#[derive(Deserialize)]
struct Plan {
    #[serde(rename = "zoneTimes", default)]
    zones: Option<Vec<Zone>>,
}

#[derive(Deserialize)]
struct Workout {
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
    workout_doc: Option<Plan>,
    icu_ctl: Option<f64>,
    icu_atl: Option<f64>,
}

impl Workout {
    fn day(&self) -> Result<NaiveDate> {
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
}

#[derive(Deserialize)]
struct Wellness {
    id: String,
    ctl: Option<f64>,
    atl: Option<f64>,
}

fn get<T: DeserializeOwned>(key: &str, endpoint: &str, dates: &str) -> Result<T> {
    let mut child = Command::new("curl")
        .args([
            "--disable",
            "--fail",
            "--silent",
            "--show-error",
            "--max-time",
            "20",
            "--config",
            "-",
        ])
        .arg(format!(
            "https://intervals.icu/api/v1/athlete/0/{endpoint}?{dates}{}",
            if endpoint == "events" {
                "&category=WORKOUT"
            } else {
                ""
            }
        ))
        .env_remove("INTERVALS_API_KEY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Could not start curl")?;
    let username = "API_KEY";
    writeln!(
        child.stdin.take().context("Missing curl stdin")?,
        "user = \"{}:{}\"",
        username,
        key
    )?;
    let output = child.wait_with_output()?;
    ensure!(
        output.status.success(),
        "Intervals.icu {endpoint}: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    serde_json::from_slice(&output.stdout)
        .with_context(|| format!("Invalid Intervals.icu {endpoint} response"))
}

impl Report {
    pub fn window(&self, start: usize, len: usize) -> Self {
        fn rebase(index: Option<usize>, start: usize, len: usize) -> Option<usize> {
            index?.checked_sub(start).filter(|&i| i < len)
        }
        Self {
            weeks: self.weeks[start..start + len].to_vec(),
            days: self.days[7 * start..7 * (start + len)].to_vec(),
            current: rebase(self.current, start, len),
            today_index: rebase(self.today_index, 7 * start, 7 * len),
        }
    }

    pub fn load(today: NaiveDate, n: usize) -> Result<Self> {
        let key = env::var("INTERVALS_API_KEY")
            .context("Set INTERVALS_API_KEY before fetching the report")?;
        ensure!(
            !key.is_empty() && !key.contains(['\"', '\\']) && !key.chars().any(char::is_control),
            "Invalid API key format"
        );
        let mut report = Self::empty(today, n);
        let first = report.weeks[0].start;
        let last = first + Days::new(report.days.len() as u64 - 1);
        let dates = format!("oldest={first}&newest={last}");
        report.fill(
            today,
            get(&key, "activities", &dates)?,
            get(&key, "events", &dates)?,
            get(&key, "wellness", &dates)?,
        )?;
        Ok(report)
    }

    pub fn empty(today: NaiveDate, n: usize) -> Self {
        let first = today - Days::new(today.weekday().num_days_from_monday() as u64 + 7 * n as u64);
        Self {
            current: Some(n),
            today_index: Some(7 * n + today.weekday().num_days_from_monday() as usize),
            weeks: (0..2 * n + 1)
                .map(|i| Week {
                    start: first + Days::new(7 * i as u64),
                    actual: Totals::default(),
                    plan: Totals::default(),
                    form: None,
                })
                .collect(),
            days: vec![None; 7 * (2 * n + 1)],
        }
    }

    fn fill(
        &mut self,
        today: NaiveDate,
        activities: Vec<Workout>,
        mut events: Vec<Workout>,
        wellness: Vec<Wellness>,
    ) -> Result<()> {
        let first = self.weeks[0].start;
        let len = self.days.len();
        let day_index = |day: NaiveDate| {
            usize::try_from((day - first).num_days())
                .ok()
                .filter(|&i| i < len)
        };
        for act in activities.iter().filter(|w| w.is_run()) {
            let day = act.day()?;
            let Some(i) = day_index(day).filter(|_| day <= today) else {
                continue;
            };
            let zones = if act.use_gap_zone_times.unwrap_or(false) {
                act.gap_zone_times.as_ref().or(act.pace_zone_times.as_ref())
            } else {
                act.pace_zone_times.as_ref()
            };
            self.weeks[i / 7].actual.add(
                act,
                zones
                    .into_iter()
                    .flatten()
                    .enumerate()
                    .map(|(i, &s)| (i < 2, s)),
            );
        }
        events.sort_by(|a, b| a.start_date_local.cmp(&b.start_date_local));
        let mut seen = HashSet::new();
        for event in &events {
            let day = event.day()?;
            let Some(i) = day_index(day) else { continue };
            if let (Some(fitness), Some(fatigue)) = (event.icu_ctl, event.icu_atl)
                && day > today
            {
                self.days[i] = Some(Condition {
                    fitness,
                    fatigue,
                    projected: true,
                });
            }
            if event.is_run()
                && seen.insert((day, &event.name, event.moving_time.map(f64::to_bits)))
            {
                let zones = event.workout_doc.as_ref().and_then(|p| p.zones.as_ref());
                self.weeks[i / 7].plan.add(
                    event,
                    zones
                        .into_iter()
                        .flatten()
                        .map(|z| (matches!(z.id.as_str(), "Z1" | "Z2"), z.secs)),
                );
            }
        }
        for w in wellness {
            let day = NaiveDate::parse_from_str(&w.id, "%Y-%m-%d")
                .context("Invalid Intervals.icu wellness date")?;
            if let (Some(i), Some(fitness), Some(fatigue)) = (day_index(day), w.ctl, w.atl)
                && day <= today
            {
                self.days[i] = Some(Condition {
                    fitness,
                    fatigue,
                    projected: false,
                });
            }
        }
        for (week, days) in self.weeks.iter_mut().zip(self.days.chunks_exact(7)) {
            week.form = days.iter().rev().find_map(|&day| day);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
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
            serde_json::from_value(json!([{"id":"2026-12-03","ctl":30,"atl":39},{"id":"2026-12-04","ctl":27,"atl":26}])).unwrap()).unwrap();
        let w = &report.weeks[1];
        assert_eq!(w.actual.km, 5.0);
        assert_eq!(w.actual.hours, 0.5);
        assert_eq!(w.actual.easy_share(), Some(75.0));
        assert_eq!(w.plan.count, 1);
        assert_eq!(w.plan.easy_share(), Some(75.0));
        assert_eq!(w.form.unwrap().form(), -12.0);
        assert!(w.form.unwrap().projected);
        assert!(!report.days[10].unwrap().projected);
        assert!(report.weeks[2].form.is_none());
    }
}
