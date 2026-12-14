//! Changes to the plan that Intervals.icu has not seen yet.

use std::collections::BTreeMap;

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use crate::workout::{PlanEvent, PlanKey};

/// How a planned workout differs from the one on Intervals.icu.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mark {
    #[default]
    None,
    New,
    Changed,
    Moved,
    Deleted,
}

/// One workout before and after: no `base` is a new workout, no `now` a deleted one.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Change {
    pub base: Option<PlanEvent>,
    pub now: Option<PlanEvent>,
}

impl Change {
    pub fn mark(&self) -> Mark {
        match (&self.base, &self.now) {
            (None, _) => Mark::New,
            (_, None) => Mark::Deleted,
            (Some(base), Some(now)) if base.same_workout(now) => Mark::Moved,
            _ => Mark::Changed,
        }
    }

    /// The workout to draw: a deleted one stays visible as it was.
    pub fn shown(&self) -> Option<&PlanEvent> {
        self.now.as_ref().or(self.base.as_ref())
    }
}

pub type Changes = BTreeMap<PlanKey, Change>;

/// A workout's new state, or `None` to delete it.
pub type Edit = (PlanKey, Option<PlanEvent>);

/// Where the cursor was: a date outlives a refresh that shifts the weeks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct At {
    pub date: NaiveDate,
    pub pair: usize,
}

/// `changes` as they were, and the cursor of the edit that replaced them.
#[derive(Clone)]
struct Snapshot {
    changes: Changes,
    at: At,
}

#[derive(Clone, Default)]
pub struct Draft {
    pub changes: Changes,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
}

impl Draft {
    /// The workout as drafted; `None` once deleted.
    pub fn event<'a>(&'a self, events: &'a [PlanEvent], key: PlanKey) -> Option<&'a PlanEvent> {
        match self.changes.get(&key) {
            Some(change) => change.now.as_ref(),
            None => events.iter().find(|e| e.key == key),
        }
    }

    /// Applies edits as one undo step. Edits that lead back to the server's version leave no
    /// change behind. Returns whether anything changed.
    pub fn apply(
        &mut self,
        at: At,
        events: &[PlanEvent],
        edits: impl IntoIterator<Item = Edit>,
    ) -> bool {
        let before = self.changes.clone();
        let mut changed = false;
        for (key, now) in edits {
            let base = match self.changes.get(&key) {
                Some(change) => change.base.clone(),
                None => events.iter().find(|e| e.key == key).cloned(),
            };
            let current = self.event(events, key);
            changed |= match (current, &now) {
                (Some(a), Some(b)) => !a.same(b),
                (a, b) => a.is_some() != b.is_some(),
            };
            let back = match (&base, &now) {
                (Some(a), Some(b)) => a.same(b),
                (a, b) => a.is_none() && b.is_none(),
            };
            if back {
                self.changes.remove(&key);
            } else {
                self.changes.insert(key, Change { base, now });
            }
        }
        if changed {
            self.undo.push(Snapshot {
                changes: before,
                at,
            });
            self.redo.clear();
        }
        changed
    }

    /// Steps back and returns where the undone edit was made.
    pub fn undo(&mut self) -> Option<At> {
        Self::step(&mut self.changes, &mut self.undo, &mut self.redo)
    }

    pub fn redo(&mut self) -> Option<At> {
        Self::step(&mut self.changes, &mut self.redo, &mut self.undo)
    }

    fn step(now: &mut Changes, from: &mut Vec<Snapshot>, to: &mut Vec<Snapshot>) -> Option<At> {
        let Snapshot { changes, at } = from.pop()?;
        to.push(Snapshot {
            changes: std::mem::replace(now, changes),
            at,
        });
        Some(at)
    }

    /// After a refresh: a workout deleted here that is gone there too needs nothing more.
    pub fn settle(&mut self, events: &[PlanEvent]) {
        self.changes
            .retain(|key, c| c.now.is_some() || events.iter().any(|e| e.key == *key));
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use uuid::Uuid;

    pub(crate) fn event(id: i64, day: u32, name: &str) -> PlanEvent {
        PlanEvent {
            key: PlanKey::Sent(id),
            start: NaiveDate::from_ymd_opt(2026, 12, day)
                .unwrap()
                .and_hms_opt(0, 0, 0)
                .unwrap(),
            sport: "Run".into(),
            name: name.into(),
            ..Default::default()
        }
    }

    const AT: At = At {
        date: NaiveDate::from_ymd_opt(2026, 12, 4).unwrap(),
        pair: 1,
    };

    #[test]
    fn edits_undo_redo_and_cancel_out() {
        let events = [event(1, 4, "Easy 50m"), event(2, 5, "Sub-T 4x6m")];
        let mut draft = Draft::default();
        let key = PlanKey::Sent(1);
        assert!(draft.apply(AT, &events, [(key, None)]));
        assert!(!draft.apply(AT, &events, [(key, None)]), "already deleted");
        assert_eq!(draft.changes[&key].mark(), Mark::Deleted);
        assert!(draft.event(&events, key).is_none());
        assert_eq!(draft.undo(), Some(AT));
        assert!(draft.changes.is_empty() && draft.undo().is_none());
        assert_eq!(draft.redo(), Some(AT));
        assert_eq!(draft.changes.len(), 1);

        assert!(draft.apply(AT, &events, [(key, Some(events[0].clone()))]));
        assert!(
            draft.changes.is_empty(),
            "back to the original is no change"
        );
        assert!(draft.redo().is_none(), "an edit drops what could be redone");

        let moved = PlanEvent {
            key: PlanKey::Sent(2),
            ..event(2, 6, "Sub-T 4x6m")
        };
        draft.apply(AT, &events, [(moved.key, Some(moved.clone()))]);
        assert_eq!(draft.changes[&moved.key].mark(), Mark::Moved);
        let renamed = PlanEvent {
            name: "Sub-T 4x5m".into(),
            ..moved
        };
        draft.apply(AT, &events, [(renamed.key, Some(renamed))]);
        assert_eq!(draft.changes[&PlanKey::Sent(2)].mark(), Mark::Changed);

        let new = PlanKey::New(Uuid::new_v4());
        let copy = PlanEvent {
            key: new,
            ..event(0, 7, "Easy 50m")
        };
        draft.apply(AT, &events, [(new, Some(copy))]);
        assert_eq!(draft.changes[&new].mark(), Mark::New);
        assert!(draft.apply(AT, &events, [(new, None)]));
        assert!(
            !draft.changes.contains_key(&new),
            "never sent, nothing to send"
        );
    }
}
