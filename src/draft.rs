//! Changes to the plan that Intervals.icu has not seen yet.

use std::collections::BTreeMap;

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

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
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct At {
    pub date: NaiveDate,
    pub pair: usize,
}

/// `changes` as they were, and the cursor of the edit that replaced them.
// PlanKey has data-bearing variants, so store the map as a list in JSON.
pub(crate) mod entries {
    use super::*;
    pub fn serialize<S: serde::Serializer>(map: &Changes, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(map.values())
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Changes, D::Error> {
        let mut map = Changes::new();
        for change in Vec::<Change>::deserialize(d)? {
            let Some(key) = change.shown().map(|e| e.key) else {
                return Err(serde::de::Error::custom("empty draft entry"));
            };
            if change.base.iter().any(|e| e.key != key) || map.insert(key, change).is_some() {
                return Err(serde::de::Error::custom("inconsistent draft keys"));
            }
        }
        Ok(map)
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Snapshot {
    #[serde(with = "entries")]
    changes: Changes,
    at: At,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Draft {
    #[serde(skip)]
    pub revision: u64,
    #[serde(with = "entries")]
    pub changes: Changes,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
}

impl Draft {
    pub fn recoverable(&self) -> bool {
        !self.changes.is_empty() || !self.undo.is_empty() || !self.redo.is_empty()
    }
    pub fn history(&self) -> (usize, usize) {
        (self.undo.len(), self.redo.len())
    }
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
            self.revision += 1;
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
        self.revision += 1;
        Self::step(&mut self.changes, &mut self.undo, &mut self.redo)
    }

    pub fn redo(&mut self) -> Option<At> {
        self.revision += 1;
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

    /// After a refresh: a workout deleted here that is gone there too needs nothing more, and
    /// one whose creation went through while the answer got lost continues under its server id.
    pub fn settle(&mut self, events: &[PlanEvent], loaded: impl Fn(NaiveDate) -> bool) {
        self.revision += 1;
        for changes in std::iter::once(&mut self.changes).chain(
            self.undo
                .iter_mut()
                .chain(&mut self.redo)
                .map(|s| &mut s.changes),
        ) {
            Self::reconcile(changes, events, &loaded);
        }
        self.trim_history();
    }

    fn trim_history(&mut self) {
        let same = |a: &Changes, b: &Changes| {
            a.len() == b.len()
                && a.iter().zip(b).all(|((ka, a), (kb, b))| {
                    ka == kb
                        && match (&a.now, &b.now) {
                            (Some(a), Some(b)) => a.same(b),
                            (None, None) => true,
                            _ => false,
                        }
                })
        };
        for stack in [&mut self.undo, &mut self.redo] {
            stack.dedup_by(|a, b| same(&a.changes, &b.changes));
            if stack
                .last()
                .is_some_and(|s| same(&s.changes, &self.changes))
            {
                stack.pop();
            }
        }
    }
    fn reconcile(changes: &mut Changes, events: &[PlanEvent], loaded: &impl Fn(NaiveDate) -> bool) {
        changes.retain(|key, c| {
            c.now.is_some()
                || c.base.as_ref().is_some_and(|e| !loaded(e.day()))
                || events.iter().any(|e| e.key == *key)
        });
        for event in events {
            let made = event.uid.and_then(|id| changes.remove(&PlanKey::New(id)));
            if let Some(now) = made.and_then(|c| c.now).filter(|now| !now.same(event)) {
                let now = Some(PlanEvent {
                    key: event.key,
                    ..now
                });
                let base = Some(event.clone());
                changes.insert(event.key, Change { base, now });
            }
        }
    }

    /// Drops what has been sent. What came before can no longer be undone here: the server
    /// has it, and the journal takes it back.
    pub fn sent(&mut self, keys: impl Iterator<Item = PlanKey>) {
        self.revision += 1;
        for key in keys {
            self.changes.remove(&key);
        }
        self.undo.clear();
        self.redo.clear();
    }

    /// Settles a conflict with the server's version: `mine` goes over it, or is dropped for it.
    pub fn resolve(&mut self, key: PlanKey, theirs: Option<PlanEvent>, mine: bool) {
        if !self.changes.contains_key(&key) {
            return;
        }
        self.revision += 1;
        // Rebase older edits too. A recreated workout needs one stable ID
        // throughout both stacks, including after a restart.
        let target = theirs
            .as_ref()
            .map_or_else(|| PlanKey::New(Uuid::new_v4()), |e| e.key);
        for changes in std::iter::once(&mut self.changes).chain(
            self.undo
                .iter_mut()
                .chain(&mut self.redo)
                .map(|s| &mut s.changes),
        ) {
            let Some(mut change) = changes.remove(&key) else {
                continue;
            };
            if !mine || theirs.as_ref().is_some_and(|e| e.paired) {
                continue;
            }
            if let Some(now) = &mut change.now {
                if theirs.as_ref().is_some_and(|e| e.same(now)) {
                    continue;
                }
                now.key = target;
                now.uid = theirs.as_ref().and_then(|e| e.uid);
            } else if theirs.is_none() {
                continue;
            }
            change.base = theirs.clone();
            changes.insert(target, change);
        }
        self.trim_history();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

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
    fn keeping_mine_rebases_history_without_undoing_an_unrelated_workout() {
        for theirs in [None, Some(event(1, 1, "changed on server"))] {
            let events = [event(1, 1, "first"), event(2, 2, "second")];
            let mut d = Draft::default();
            let key = events[0].key;
            d.apply(AT, &events, [(key, Some(event(1, 1, "mine")))]);
            d.apply(AT, &events, [(events[1].key, None)]);
            d.resolve(key, theirs.clone(), true);
            let resolved = *d.changes.keys().find(|k| **k != events[1].key).unwrap();
            assert_eq!(d.undo(), Some(AT));
            assert_eq!(d.changes.len(), 1);
            let c = &d.changes[&resolved];
            assert_eq!(c.shown().unwrap().name, "mine");
            assert_eq!(
                c.base.as_ref().map(|e| &e.name),
                theirs.as_ref().map(|e| &e.name)
            );
            d.undo();
            assert!(d.changes.is_empty());
            d.redo();
            assert!(d.changes.contains_key(&resolved));
        }
    }
    #[test]
    fn taking_theirs_survives_undo_and_redo_of_other_workouts() {
        let mut d = Draft::default();
        let base = event(1, 1, "base");
        let key = base.key;
        let events = [base, event(2, 2, "second")];
        d.apply(AT, &events, [(key, Some(event(1, 2, "mine")))]);
        d.apply(AT, &events, [(events[1].key, None)]);
        d.resolve(key, Some(event(1, 1, "theirs")), false);
        d.undo();
        assert!(d.changes.is_empty());
        d.redo();
        assert!(!d.changes.contains_key(&key));
    }

    #[test]
    fn conflicts_resolve_either_way_and_lost_answers_settle() {
        let events = [event(1, 4, "Easy 50m"), event(2, 5, "Sub-T 4x6m")];
        let theirs = event(1, 4, "Easy 60m");
        let key = PlanKey::Sent(1);
        let mut draft = Draft::default();
        let moved = event(1, 6, "Easy 50m");
        draft.apply(AT, &events, [(key, Some(moved.clone()))]);
        let mut mine = draft.clone();
        mine.resolve(key, Some(theirs.clone()), true);
        let change = &mine.changes[&key];
        assert_eq!(change.base.as_ref().unwrap().name, "Easy 60m");
        assert_eq!(change.now.as_ref().unwrap().day(), moved.day());
        let mut gone = draft.clone();
        gone.resolve(key, None, true);
        let (new, change) = gone.changes.first_key_value().unwrap();
        assert!(matches!(new, PlanKey::New(_)) && change.mark() == Mark::New);
        draft.resolve(key, Some(theirs), false);
        assert!(draft.changes.is_empty());

        let PlanKey::New(id) = *new else { panic!() };
        let made = PlanEvent {
            uid: Some(id),
            ..event(9, 6, "Easy 50m")
        };
        gone.settle(&[made], |_| true);
        assert!(gone.changes.is_empty(), "it was created after all");
        assert!(!gone.recoverable());
    }

    #[test]
    fn refresh_reconciles_redo_and_preserves_out_of_window_deletes() {
        let mut draft = Draft::default();
        let uid = Uuid::new_v4();
        let key = PlanKey::New(uid);
        let mut copy = event(9, 6, "Easy");
        copy.key = key;
        draft.apply(AT, &[], [(key, Some(copy))]);
        draft.undo();
        let made = PlanEvent {
            uid: Some(uid),
            ..event(9, 6, "Easy")
        };
        draft.settle(std::slice::from_ref(&made), |_| true);
        draft.redo();
        assert!(draft.changes.is_empty());
        let key = made.key;
        draft.apply(AT, &[made], [(key, None)]);
        draft.settle(&[], |_| false);
        assert!(draft.changes.contains_key(&key));
    }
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
