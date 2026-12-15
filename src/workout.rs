//! A planned workout as the calendar stores it, and what it amounts to.

use std::collections::BTreeMap;

use chrono::{NaiveDate, NaiveDateTime};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    data::{Step, Zones},
    script::Script,
};

/// Server id, or a uuid made here for a workout that has not been sent yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum PlanKey {
    Sent(i64),
    New(Uuid),
}

impl Default for PlanKey {
    fn default() -> Self {
        Self::Sent(0)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Metrics {
    pub secs: f64,
    pub meters: f64,
    pub load: Option<f64>,
    /// Seconds in zones 1 to 7.
    pub zones: [f64; 7],
    pub steps: Vec<Step>,
    /// Seconds in each step's zone, reps written out; zone 0 means unknown.
    pub profile: Vec<(f64, u8)>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PlanEvent {
    pub key: PlanKey,
    pub start: NaiveDateTime,
    pub sport: String,
    pub name: String,
    pub description: String,
    pub metrics: Metrics,
    /// A run has been matched to it, which locks it.
    pub paired: bool,
    /// When the server last changed it, to notice edits made elsewhere.
    pub updated: Option<String>,
    /// The id it was created under here, which the server keeps as `external_id`.
    pub uid: Option<Uuid>,
    /// Fields that travel with a copy but mean nothing here: colour, tags, indoor.
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// Lines count from one in the editor. Rows index the selected workouts.
#[derive(Debug)]
pub struct FileError {
    pub row: usize,
    pub line: usize,
    pub message: String,
}

impl FileError {
    pub fn new(row: usize, line: usize, message: impl Into<String>) -> Self {
        Self {
            row,
            line,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for FileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Line {}: {}", self.line, self.message)
    }
}

impl PlanEvent {
    pub fn day(&self) -> NaiveDate {
        self.start.date()
    }

    /// Same workout on the same day, whatever the server has computed or stamped on it since.
    pub fn same(&self, other: &Self) -> bool {
        self.start == other.start && self.same_workout(other)
    }

    pub fn same_workout(&self, other: &Self) -> bool {
        self.sport == other.sport
            && self.name == other.name
            && self.description == other.description
            && self.extra == other.extra
    }

    /// This workout with other text, and the numbers that go with it.
    pub fn with_text(&self, description: String, zones: &Zones) -> Self {
        Self {
            metrics: zones.measure(&Script::parse(&description).steps()),
            description,
            ..self.clone()
        }
    }

    /// The file an editor gets.
    pub fn to_file(&self) -> String {
        let text = self.description.replace("\r\n", "\n");
        format!("name: {}\ndate: {}\n\n{text}\n", self.name, self.day())
    }

    pub fn template_file(&self) -> String {
        format!(
            "name: {}\n\n{}\n",
            self.name,
            self.description.replace("\r\n", "\n")
        )
    }

    /// Reads that file back, or says what is wrong with it.
    pub fn read_file(&self, file: &str, zones: &Zones) -> Result<Self, FileError> {
        let file = file.replace("\r\n", "\n");
        let mut event = self.clone();
        let mut body = None;
        for (i, line) in file.split_inclusive('\n').enumerate() {
            let start = line.as_ptr() as usize - file.as_ptr() as usize + line.len();
            let wrong = |what: &str| Err(FileError::new(0, i + 1, what));
            let line = line.trim();
            if line.is_empty() {
                body = Some((i + 1, &file[start..]));
                break;
            }
            match line
                .split_once(':')
                .map(|(key, value)| (key.trim(), value.trim()))
            {
                Some(("name", "")) => return wrong("the name is empty"),
                Some(("name", name)) => event.name = name.into(),
                Some(("date", date)) => match date.parse::<NaiveDate>() {
                    Ok(date) => event.start = date.and_time(self.start.time()),
                    Err(_) => return wrong(&format!("\"{date}\" isn't a date like 2026-12-31")),
                },
                _ => return wrong("only name: and date: go above the empty line"),
            }
        }
        let (above, body) = body.ok_or_else(|| {
            FileError::new(
                0,
                file.lines().count().max(1),
                "Keep a blank line before the steps",
            )
        })?;
        let body = body.strip_suffix('\n').unwrap_or(body);
        if body == self.description.replace("\r\n", "\n") {
            return Ok(event);
        }
        if let Some((line, what)) = Script::parse(body).problem(&self.description) {
            return Err(FileError::new(0, above + line + 1, what));
        }
        Ok(event.with_text(body.into(), zones))
    }
}

/// Section order preserves identity even when two workouts share a name and date.
pub fn read_sections(
    text: &str,
    events: &[PlanEvent],
    zones: &Zones,
    calendar: bool,
) -> Result<Vec<PlanEvent>, FileError> {
    let text = text.replace("\r\n", "\n");
    let multiple = events.len() > 1;
    let mut parts = text.split("\n### workout ");
    let mut out = Vec::with_capacity(events.len());
    let mut line = 1;
    let broken = |row, line| {
        FileError::new(
            row,
            line,
            "Keep all ### workout headings in their original order",
        )
    };
    for (i, event) in events.iter().enumerate() {
        let section = parts
            .next()
            .ok_or_else(|| broken(i, text.lines().count().max(1)))?;
        let body = if multiple {
            let header = if i == 0 {
                section
                    .strip_prefix("### workout ")
                    .ok_or_else(|| broken(i, line))?
            } else {
                section
            };
            let (number, body) = header.split_once('\n').ok_or_else(|| broken(i, line))?;
            if number != (i + 1).to_string() {
                return Err(broken(i, line));
            }
            line += 1;
            body
        } else {
            section
        };
        let mut lines = body.lines();
        if !lines.next().is_some_and(|s| s.starts_with("name:")) {
            return Err(FileError::new(i, line, "Keep the name: field"));
        }
        if calendar && !lines.next().is_some_and(|s| s.starts_with("date:")) {
            return Err(FileError::new(i, line + 1, "Keep the date: field"));
        }
        let blank = line + 1 + usize::from(calendar);
        if lines.next() != Some("") {
            return Err(FileError::new(
                i,
                blank,
                "Keep a blank line before the steps",
            ));
        }
        let original = if calendar {
            event.to_file()
        } else {
            event.template_file()
        };
        if body.trim_end() == original.trim_end() {
            out.push(event.clone());
        } else {
            let edited = event
                .read_file(body, zones)
                .map_err(|e| FileError::new(i, line + e.line - 1, e.message))?;
            if edited.description.trim().is_empty() && !event.description.trim().is_empty() {
                return Err(FileError::new(i, blank, "Workout has no steps"));
            }
            out.push(edited);
        }
        line += body.matches('\n').count() + 1;
    }
    if parts.next().is_some() {
        return Err(broken(events.len().saturating_sub(1), line));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_sections_keep_duplicate_workouts_distinct() {
        let zones = Zones::default();
        let event = |id| {
            crate::draft::tests::event(id, 4, "Easy").with_text("- 30m 70% Pace\n".into(), &zones)
        };
        let events = [event(1), event(2)];
        let file = format!(
            "### workout 1\n{}\n### workout 2\n{}",
            events[0].to_file(),
            events[1].to_file()
        );
        let parse = |s: &str| read_sections(s, &events, &zones, true);
        let renamed = parse(&file.replacen("Easy", "Short", 1).replace('\n', "\r\n")).unwrap();
        assert_eq!(renamed[0].key, events[0].key);
        assert_eq!(renamed[0].name, "Short");
        assert_eq!(renamed[0].description, events[0].description);
        assert!(renamed[1].same(&events[1]));
        for invalid in [
            file.replace("workout 2", "workout 1"),
            file.replace("workout 1", "workout 2"),
            file.split("### workout 2").next().unwrap().into(),
            file.replace("date:", "name: duplicate\ndate:"),
            file.replace("date:", "missing:"),
            file.replace("2026-12-04", "later"),
            format!("{file}\n### workout 3\n{}", events[0].to_file()),
        ] {
            assert!(parse(&invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn a_file_comes_back_as_the_workout_it_describes() {
        let zones = Zones::default();
        let event = crate::draft::tests::event(1, 4, "Sub-T 2x12m").with_text(
            "\nWarmup\n- 11m normal 72-76% Pace\n\n2x\n- 12m 94-96% Pace\n- 2m 1-60% Pace".into(),
            &zones,
        );
        let file = event.to_file();
        assert!(event.read_file(&file, &zones).unwrap().same(&event));
        let shorter = file.replace("12m 94", "10m 94").replace("2x12m", "2x10m");
        let edited = event
            .read_file(&shorter.replace("12-04", "12-06"), &zones)
            .unwrap();
        assert_eq!(edited.name, "Sub-T 2x10m");
        assert_eq!(edited.day().to_string(), "2026-12-06");
        assert_eq!(edited.metrics.secs, event.metrics.secs - 240.0);
        assert!(edited.metrics.load < event.metrics.load);
        assert_eq!(edited.description, event.description.replace("12m", "10m"));
        let wrong = |from: &str, to: &str| {
            let result = event.read_file(&file.replace(from, to), &zones);
            result.map(|_| ()).unwrap_err().to_string()
        };
        assert_eq!(
            wrong("12m 94", "12mm 94"),
            "Line 9: \"12mm\" isn't a duration"
        );
        assert!(wrong("2026-12-04", "friday").starts_with("Line 2: \"friday\""));
        assert!(wrong("Sub-T 2x12m", "").starts_with("Line 1: the name"));
        assert!(wrong("\n\n\nWarmup", "\nWarmup").starts_with("Line 3: only name"));
    }
}
