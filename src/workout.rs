//! A planned workout as the calendar stores it, and what it amounts to.

use std::collections::BTreeMap;

use chrono::{NaiveDate, NaiveDateTime};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::data::Step;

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
}
