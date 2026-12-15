//! All traffic with Intervals.icu, and the only place that reads the API key.

use std::{collections::BTreeMap, env, time::Duration};

use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::{Engine, prelude::BASE64_STANDARD};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use ureq::http::{Request, StatusCode};

use crate::{
    data::{EXTRA, Workout, Zones},
    draft::{Change, Changes},
    library::{Folder, Place, RawFolder, Saving},
    workout::{PlanEvent, PlanKey},
};

const SERVER: &str = "https://intervals.icu";
/// A season of streams stays far below this; it only stops a runaway response.
const LIMIT: u64 = 200 << 20;

pub struct Api {
    server: String,
    authorization: String,
    agent: ureq::Agent,
}

/// What came of sending a draft: the changes the server took, with its version as `now`, and
/// the error that stopped the rest.
pub struct Outcome {
    pub sent: Vec<(PlanKey, Change)>,
    pub error: Option<String>,
}

impl Api {
    pub fn from_env() -> Result<Self> {
        let key = env::var("INTERVALS_API_KEY").context("Set INTERVALS_API_KEY")?;
        ensure!(
            !key.is_empty() && !key.chars().any(char::is_control),
            "Invalid API key format"
        );
        Ok(Self::new(SERVER, &key))
    }

    fn new(server: &str, key: &str) -> Self {
        // No redirects: the key goes to the server named here and nowhere else.
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .https_only(server == SERVER)
            .http_status_as_error(false)
            .max_redirects(0)
            .user_agent("intervals-weeks")
            .build()
            .into();
        Self {
            server: server.into(),
            authorization: format!("Basic {}", BASE64_STANDARD.encode(format!("API_KEY:{key}"))),
            agent,
        }
    }

    fn call(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<(StatusCode, Vec<u8>)> {
        let request = Request::builder()
            .method(method)
            .uri(format!("{}/api/v1/{path}", self.server))
            .header("Authorization", &self.authorization);
        let response = match body {
            Some(body) => self.agent.run(
                request
                    .header("Content-Type", "application/json")
                    .body(serde_json::to_vec(body)?)?,
            ),
            None => self.agent.run(request.body(())?),
        };
        let mut response =
            response.map_err(|err| anyhow!("Couldn't reach Intervals.icu: {err}"))?;
        let body = response
            .body_mut()
            .with_config()
            .limit(LIMIT)
            .read_to_vec()
            .map_err(|err| anyhow!("Couldn't reach Intervals.icu: {err}"))?;
        Ok((response.status(), body))
    }

    fn json<T: DeserializeOwned>(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<T> {
        let (status, body) = self.call(method, path, body)?;
        let endpoint = path.split('?').next().unwrap_or(path);
        if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
            bail!("Intervals.icu rejected the API key");
        }
        if !status.is_success() {
            let reason = serde_json::from_slice::<Value>(&body)
                .ok()
                .and_then(|v| Some(v.get("error")?.as_str()?.to_string()));
            bail!(
                "Intervals.icu {endpoint}: {}",
                reason.unwrap_or_else(|| status.to_string())
            );
        }
        serde_json::from_slice(&body)
            .with_context(|| format!("Invalid Intervals.icu {endpoint} response"))
    }

    pub fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        self.json("GET", path, None)
    }

    /// The server's version of every workout that changed there since the draft was made;
    /// `None` when it is gone.
    pub fn conflicts(
        &self,
        changes: &Changes,
        zones: &Zones,
    ) -> Result<BTreeMap<PlanKey, Option<PlanEvent>>> {
        let bases: Vec<&PlanEvent> = changes.values().filter_map(|c| c.base.as_ref()).collect();
        let days = || {
            changes
                .values()
                .flat_map(|c| c.base.iter().chain(&c.now))
                .map(PlanEvent::day)
        };
        let (Some(first), Some(last)) = (days().min(), days().max()) else {
            return Ok(BTreeMap::new());
        };
        let events: Vec<Workout> =
            self.get(&format!("athlete/0/events?oldest={first}&newest={last}"))?;
        let mut there = BTreeMap::new();
        let mut counts = BTreeMap::new();
        for mut event in events {
            *counts.entry(event.day()?).or_insert(0usize) += 1;
            if !event.is_workout() {
                continue;
            }
            let event = zones.plan_event(&mut event)?;
            ensure!(
                !event
                    .uid
                    .is_some_and(|id| changes.contains_key(&PlanKey::New(id))),
                "Workout already created · {} then {} to reconcile before sending",
                crate::keys::labels::BACK,
                crate::keys::labels::REFRESH
            );
            there.insert(event.key, event);
        }
        let mut out = BTreeMap::new();
        for base in bases {
            let theirs = match there.remove(&base.key) {
                Some(event) => Some(event),
                None => self.event(base.key, zones)?,
            };
            let same = theirs.as_ref().is_some_and(|t| {
                !t.paired && !base.paired && t.updated == base.updated && t.same(base)
            });
            if !same {
                out.insert(base.key, theirs);
            }
        }
        if out.is_empty() {
            // The server checks its daily limit on each write. Creations
            // precede moves, and later deletions cannot free a slot early.
            let (new, existing): (Vec<_>, Vec<_>) =
                changes.values().partition(|c| c.base.is_none());
            for change in new.into_iter().chain(existing) {
                let Some(now) = &change.now else {
                    continue;
                };
                if let Some(base) = &change.base {
                    if base.day() == now.day() {
                        continue;
                    }
                    if let Some(count) = counts.get_mut(&base.day()) {
                        *count = count.saturating_sub(1);
                    }
                }
                let day = now.day();
                let count = counts.entry(day).or_default();
                ensure!(
                    *count < 20,
                    "{day} would exceed 20 events · free a slot before adding or moving workouts"
                );
                *count += 1;
            }
        }
        Ok(out)
    }

    pub fn library(&self, zones: &Zones) -> Result<Vec<Folder>> {
        let folders: Vec<RawFolder> = self.get("athlete/0/folders")?;
        Ok(folders
            .into_iter()
            .map(|f| Folder::read(f, zones))
            .collect())
    }

    #[cfg(test)]
    pub fn manage(&self, change: &crate::library::manage::Change, zones: &Zones) -> Result<String> {
        self.manage_tracked(change, zones, &mut Vec::new())
    }

    pub fn manage_tracked(
        &self,
        change: &crate::library::manage::Change,
        zones: &Zones,
        confirmed: &mut Vec<crate::library::history::Record>,
    ) -> Result<String> {
        use crate::library::manage::Change;
        let library = self.library(zones)?;
        let items: Vec<_> = match change {
            Change::Restore(items) => {
                crate::library::history::check_restore(items, &library)?;
                for (i, item) in items.iter().enumerate() {
                    self.save(&Saving {
                        event: item.event.clone(),
                        place: Place::Folder(item.folder),
                    })
                    .with_context(|| {
                        format!(
                            "Restored {i}/{} · check {} before retrying",
                            items.len(),
                            item.event.name
                        )
                    })?;
                }
                return Ok(format!(
                    "Restored {}",
                    crate::planner::count(items.len(), "template")
                ));
            }
            Change::Remove(items) => items.iter().collect(),
            Change::Update(pairs) => {
                for (item, event) in pairs {
                    ensure!(
                        item.event.key == event.key && item.event.start == event.start,
                        "Template identity changed"
                    );
                }
                pairs.iter().map(|(item, _)| item).collect()
            }
        };
        ensure!(!items.is_empty(), "No templates selected");
        let mut ids = Vec::new();
        for item in &items {
            let PlanKey::Sent(id) = item.event.key else {
                bail!("Not a saved template")
            };
            ensure!(
                id > 0 && !ids.contains(&id),
                "Invalid or duplicate template ID"
            );
            let found = library
                .iter()
                .find(|f| !f.plan && f.id == item.folder)
                .and_then(|f| f.workouts.iter().find(|e| e.key == item.event.key));
            ensure!(
                found.is_some_and(|e| e.same(&item.event) && e.updated == item.event.updated),
                "{} changed in the library. Reload to review.",
                item.event.name
            );
            ids.push(id);
        }
        match change {
            Change::Restore(_) => unreachable!(),
            Change::Update(pairs) => {
                for (i, (item, event)) in pairs.iter().enumerate() {
                    let path = format!("athlete/0/workouts/{}", ids[i]);
                    let body = update(&item.event, event);
                    if body == json!({}) {
                        continue;
                    }
                    let result = self.call("PUT", &path, Some(&body));
                    ensure!(
                        result.is_ok_and(|(s, _)| s.is_success()),
                        "Confirmed {i}/{} updates. Check {} before retrying.",
                        pairs.len(),
                        item.event.name
                    );
                    confirmed.push((item.clone(), Some(event.clone())));
                }
                Ok(format!(
                    "Saved {}",
                    crate::planner::count(pairs.len(), "template")
                ))
            }
            Change::Remove(_) => {
                for (i, id) in ids.iter().enumerate() {
                    let result = self.call("DELETE", &format!("athlete/0/workouts/{id}"), None);
                    ensure!(
                        result.is_ok_and(|(s, _)| s.is_success()),
                        "Confirmed {i}/{} deletions. Check {} before retrying.",
                        ids.len(),
                        items[i].event.name
                    );
                    confirmed.push((items[i].clone(), None));
                }
                Ok(format!("Deleted {} templates", ids.len()))
            }
        }
    }

    pub fn paste_templates(
        &self,
        paste: &crate::library::manage::Paste,
        zones: &Zones,
    ) -> Result<String> {
        let folders = self.library(zones)?;
        let folder = folders
            .iter()
            .find(|f| !f.plan && f.id == paste.folder && f.name == paste.name)
            .context("Destination changed. Reload the library.")?;
        let mut names: std::collections::BTreeSet<_> =
            folder.workouts.iter().map(|e| &e.name).collect();
        let total = paste.events.len();
        ensure!(total > 0, "Nothing to paste");
        for e in &paste.events {
            ensure!(
                names.insert(&e.name),
                "{} already exists. Review the paste again.",
                e.name
            );
        }
        for (i, event) in paste.events.iter().enumerate() {
            self.save(&Saving {
                event: event.clone(),
                place: Place::Folder(folder.id),
            })
            .with_context(|| {
                format!(
                    "Confirmed {i}/{total} copies. Check {} before retrying.",
                    event.name
                )
            })?;
        }
        Ok(format!(
            "Pasted {} into {}",
            crate::planner::count(total, "template"),
            folder.name
        ))
    }

    /// Saves a workout as a template in the library.
    pub fn save(&self, saving: &Saving) -> Result<()> {
        let mut body = fields(&saving.event);
        let folder = match &saving.place {
            Place::Over(id) => {
                for field in EXTRA {
                    // What the old one had and this one hasn't goes.
                    if body.get(field).is_none() {
                        body[field] = Value::Null;
                    }
                }
                let path = format!("athlete/0/workouts/{id}");
                return self.json("PUT", &path, Some(&body)).map(|_: Value| ());
            }
            Place::Folder(id) => *id,
            Place::NewFolder(name) => {
                let folder = json!({"type": "FOLDER", "name": name});
                let made: Value = self.json("POST", "athlete/0/folders", Some(&folder))?;
                let id = made.get("id").and_then(Value::as_i64);
                id.context("Intervals.icu made a folder without an id")?
            }
        };
        body["folder_id"] = json!(folder);
        self.json("POST", "athlete/0/workouts", Some(&body))
            .map(|_: Value| ())
    }

    fn event(&self, key: PlanKey, zones: &Zones) -> Result<Option<PlanEvent>> {
        let PlanKey::Sent(id) = key else {
            return Ok(None);
        };
        let path = format!("athlete/0/events/{id}");
        let (status, body) = self.call("GET", &path, None)?;
        if status == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        ensure!(
            status.is_success(),
            "Unable to check workout {id} ({status})"
        );
        let mut raw: Workout = serde_json::from_slice(&body)?;
        let event = zones.plan_event(&mut raw)?;
        ensure!(event.key == key, "Unexpected workout in conflict check");
        Ok(Some(event))
    }

    pub fn send_checked(
        &self,
        changes: &Changes,
        zones: &Zones,
        progress: impl FnMut(usize),
    ) -> Outcome {
        let checked = self.conflicts(changes, zones).and_then(|c| {
            ensure!(
                c.is_empty(),
                "Calendar changed during review · review again"
            );
            Ok(())
        });
        match checked {
            Ok(()) => self.send(changes, zones, progress),
            Err(e) => Outcome {
                sent: vec![],
                error: Some(e.to_string()),
            },
        }
    }
    /// Creates, then updates, then deletes, so a failure never loses a workout whose
    /// replacement is not there yet. Reports how many are done as it goes.
    pub fn send(
        &self,
        changes: &Changes,
        zones: &Zones,
        mut progress: impl FnMut(usize),
    ) -> Outcome {
        let mut sent = Vec::new();
        let result = (|| -> Result<()> {
            ensure!(
                !changes
                    .values()
                    .any(|c| c.base.iter().chain(&c.now).any(|e| e.paired)),
                "Completed workouts are locked"
            );
            let new: Vec<_> = changes
                .iter()
                .filter_map(|(key, c)| Some((key, c, c.now.as_ref()?)))
                .filter(|(_, c, _)| c.base.is_none())
                .collect();
            if !new.is_empty() {
                let body = new.iter().map(|(key, _, now)| create(key, now)).collect();
                // The id made here goes along, so sending again after a lost answer
                // updates the workout instead of adding a second one.
                let events: Vec<Workout> =
                    self.json("POST", "athlete/0/events/bulk?upsert=true", Some(&body))?;
                for mut event in events {
                    let now = zones.plan_event(&mut event)?;
                    ensure!(
                        matches!(now.key,PlanKey::Sent(id) if id>0) && !now.paired,
                        "Unexpected creation confirmation · refresh before retrying"
                    );
                    let key = now.uid.map(PlanKey::New);
                    let (key, change, _) = new
                        .iter()
                        .find(|(k, ..)| Some(**k) == key)
                        .context("Intervals.icu created a workout under another id")?;
                    ensure!(
                        !sent.iter().any(|(k, _)| k == *key),
                        "Duplicate confirmation"
                    );
                    let base = change.base.clone();
                    sent.push((
                        **key,
                        Change {
                            base,
                            now: Some(now),
                        },
                    ));
                }
                ensure!(
                    sent.len() == new.len(),
                    "Only {} of {} creations confirmed",
                    sent.len(),
                    new.len()
                );
                progress(sent.len());
            }
            for (key, change) in changes {
                if let (PlanKey::Sent(id), Some(base), Some(now)) = (key, &change.base, &change.now)
                {
                    let body = update(base, now);
                    let mut event: Workout =
                        self.json("PUT", &format!("athlete/0/events/{id}"), Some(&body))?;
                    let event = zones.plan_event(&mut event)?;
                    ensure!(event.key == *key, "Wrong workout confirmed");
                    let now = Some(event);
                    sent.push((
                        *key,
                        Change {
                            base: Some(base.clone()),
                            now,
                        },
                    ));
                    progress(sent.len());
                }
            }
            let gone: Vec<_> = changes.iter().filter(|(_, c)| c.now.is_none()).collect();
            if !gone.is_empty() {
                let ids = gone.iter().filter_map(|(key, _)| match key {
                    PlanKey::Sent(id) => Some(json!({"id": id})),
                    PlanKey::New(_) => None,
                });
                let reply: Value =
                    self.json("PUT", "athlete/0/events/bulk-delete", Some(&ids.collect()))?;
                ensure!(
                    reply["eventsDeleted"].as_u64() == Some(gone.len() as u64),
                    "Deletion count unconfirmed · refresh before retrying"
                );
                sent.extend(gone.into_iter().map(|(key, c)| (*key, c.clone())));
                progress(sent.len());
            }
            Ok(())
        })();
        Outcome {
            sent,
            error: result.err().map(|err| format!("{err:#}")),
        }
    }
}

fn time(event: &PlanEvent) -> String {
    event.start.format("%Y-%m-%dT%H:%M:%S").to_string()
}

fn create(key: &PlanKey, event: &PlanEvent) -> Value {
    let mut body = fields(event);
    body["category"] = json!("WORKOUT");
    body["start_date_local"] = json!(time(event));
    if let PlanKey::New(id) = key {
        body["external_id"] = json!(id);
    }
    body
}

/// What a workout is, on the calendar or in the library.
fn fields(event: &PlanEvent) -> Value {
    let mut body = json!({
        "type": event.sport,
        "name": event.name,
        "description": event.description,
    });
    // Without steps the server has nothing to work these out from.
    let m = &event.metrics;
    if m.steps.is_empty() {
        for (field, value) in [
            ("moving_time", m.secs),
            ("distance", m.meters),
            ("icu_training_load", m.load.unwrap_or_default()),
        ] {
            if value > 0.0 {
                body[field] = json!(value.round() as i64);
            }
        }
    }
    for (field, value) in &event.extra {
        body[field] = value.clone();
    }
    body
}

/// Only the fields that differ.
fn update(base: &PlanEvent, now: &PlanEvent) -> Value {
    let mut body = json!({});
    if base.start != now.start {
        body["start_date_local"] = json!(time(now));
    }
    for (field, a, b) in [
        ("type", &base.sport, &now.sport),
        ("name", &base.name, &now.name),
        ("description", &base.description, &now.description),
    ] {
        if a != b {
            body[field] = json!(b);
        }
    }
    for field in base.extra.keys().chain(now.extra.keys()) {
        let value = now.extra.get(field);
        if base.extra.get(field) != value {
            body[field] = value.cloned().unwrap_or(Value::Null);
        }
    }
    body
}

#[cfg(test)]
pub(crate) mod tests {
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
        sync::{Arc, Mutex},
        thread,
    };

    use uuid::Uuid;

    use super::*;
    use crate::draft::tests::event;

    type Log = Arc<Mutex<Vec<(String, Value)>>>;

    /// A server that answers with `reply(request line, body)` and keeps what it was asked.
    pub(crate) fn stub(
        reply: impl Fn(&str, &Value) -> (u16, Value) + Send + 'static,
    ) -> (Api, Log) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let log = Log::default();
        let seen = log.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let (mut first, mut length) = (String::new(), 0);
                reader.read_line(&mut first).unwrap();
                let request = first
                    .rsplit_once(' ')
                    .unwrap()
                    .0
                    .replace("/api/v1/athlete/0/", "");
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    let line = line.trim().to_lowercase();
                    if line.is_empty() {
                        break;
                    }
                    if let Some(n) = line.strip_prefix("content-length: ") {
                        length = n.parse().unwrap();
                    }
                    if let Some(auth) = line.strip_prefix("authorization: ") {
                        assert_eq!(auth, "basic qvbjx0tfwtpr", "API_KEY:k in base64");
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
                let (status, answer) = reply(&request, &body);
                seen.lock().unwrap().push((request, body));
                let answer = answer.to_string();
                write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                    answer.len()
                )
                .unwrap();
            }
        });
        (Api::new(&address, "k"), log)
    }

    fn raw(id: i64, day: u32, name: &str, updated: &str) -> Value {
        json!({"id": id, "type": "Run", "name": name, "updated": updated,
            "start_date_local": format!("2026-12-{day:02}T00:00:00")})
    }

    fn changes() -> (Changes, Uuid) {
        let id = Uuid::new_v4();
        let base = |id, day, name| PlanEvent {
            updated: Some("a".into()),
            ..event(id, day, name)
        };
        let change = |base: Option<PlanEvent>, now| Change { base, now };
        let changes = BTreeMap::from([
            (PlanKey::Sent(1), change(Some(base(1, 4, "Easy")), None)),
            (
                PlanKey::Sent(2),
                change(Some(base(2, 5, "Sub-T")), Some(base(2, 6, "Sub-T"))),
            ),
            (PlanKey::New(id), change(None, Some(event(0, 7, "Copy")))),
        ]);
        (changes, id)
    }

    #[test]
    fn paste_creates_only_new_templates_and_reports_partial_saves() {
        use crate::library::manage::Paste;
        for status in [200, 409] {
            let (api, log) = stub(move |request, body| match request {
                "GET folders" => (
                    200,
                    json!([{"id":7,"type":"FOLDER","name":"Runs","children":[
                        {"id":41,"type":"Run","name":"Easy","description":"- 20m 70% Pace"}
                    ]}]),
                ),
                "POST workouts" if body["name"] == "Hills" => (status, json!({"id":43})),
                "POST workouts" => (200, json!({"id":42})),
                _ => (404, json!({})),
            });
            let zones = Zones::default();
            let mut paste = Paste {
                folder: 7,
                name: "Runs".into(),
                events: vec![event(1, 4, "Easy (copy)"), event(2, 5, "Easy")],
            };
            assert!(api.paste_templates(&paste, &zones).is_err());
            assert_eq!(log.lock().unwrap().len(), 1);
            paste.events[1].name = "Hills".into();
            let result = api.paste_templates(&paste, &zones);
            if status == 409 {
                assert!(result.unwrap_err().to_string().contains("Confirmed 1/2"));
            } else {
                assert_eq!(result.unwrap(), "Pasted 2 templates into Runs");
            }
            let calls = log.lock().unwrap();
            assert_eq!(calls.len(), 4);
            for (method, body) in &calls[2..] {
                assert_eq!(method, "POST workouts");
                assert_eq!(body["folder_id"], 7);
                assert!(body.get("id").is_none() && body.get("start_date_local").is_none());
            }
        }
    }

    #[test]
    fn recovering_deleted_templates_only_creates_in_the_original_folder() {
        use crate::library::manage::{Change as Task, Item};
        let (api, log) = stub(|request, _| match request {
            "GET folders" => (
                200,
                json!([{"id":7,"type":"FOLDER","name":"Runs","children":[{"id":42,"type":"Run","name":"Taken"}]}]),
            ),
            "POST workouts" => (200, json!({"id":81})),
            _ => (404, json!({})),
        });
        let restore = |name: &str| {
            Task::Restore(vec![Item {
                folder: 7,
                name: "Runs".into(),
                event: event(1, 4, name),
            }])
        };
        let zones = Zones::default();
        assert!(api.manage(&restore("Taken"), &zones).is_err());
        api.manage(&restore("Long"), &zones).unwrap();
        let calls = log.lock().unwrap();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[2].0, "POST workouts");
        assert_eq!(calls[2].1["folder_id"], 7);
        assert!(calls[2].1.get("id").is_none());
    }

    #[test]
    fn bulk_template_edit_checks_every_original_and_reports_partial_updates() {
        use crate::library::manage::{Change as Task, Item};
        let zones = Zones::default();
        for status in [200, 409] {
            let (api, log) = stub(move |request, _| match request {
                "GET folders" => (
                    200,
                    json!([{"id":7,"type":"FOLDER","name":"Runs","children":[
                        {"id":41,"type":"Run","name":"Sub-T 1","description":"- 12m 70% Pace"},
                        {"id":42,"type":"Run","name":"Sub-T 2","description":"- 12m 70% Pace"}
                    ]}]),
                ),
                "PUT workouts/41" => (200, json!({})),
                "PUT workouts/42" => (status, json!({})),
                _ => (404, json!({})),
            });
            let pairs: Vec<_> = api
                .library(&zones)
                .unwrap()
                .remove(0)
                .workouts
                .into_iter()
                .map(|event| {
                    let edited = event.with_text("- 9m 70% Pace".into(), &zones);
                    (
                        Item {
                            folder: 7,
                            name: "Runs".into(),
                            event,
                        },
                        edited,
                    )
                })
                .collect();
            let mut stale = pairs.clone();
            stale[1].0.event.updated = Some("older".into());
            assert!(api.manage(&Task::Update(stale), &zones).is_err());
            assert!(log.lock().unwrap().iter().all(|(r, _)| r == "GET folders"));
            let mut confirmed = vec![];
            let result = api.manage_tracked(&Task::Update(pairs), &zones, &mut confirmed);
            assert_eq!(confirmed.len(), if status == 409 { 1 } else { 2 });
            if status == 409 {
                assert!(
                    result
                        .unwrap_err()
                        .to_string()
                        .contains("Confirmed 1/2 updates")
                );
            } else {
                assert_eq!(result.unwrap(), "Saved 2 templates");
            }
            let calls = log.lock().unwrap();
            assert_eq!(calls.len(), 5);
            for (i, (r, body)) in calls[3..].iter().enumerate() {
                assert_eq!(r, &format!("PUT workouts/{}", 41 + i));
                assert_eq!(*body, json!({"description":"- 9m 70% Pace"}));
            }
        }
    }

    #[test]
    fn library_checks_all_targets_before_writing_and_reports_partial_deletes() {
        use crate::library::manage::{Change as Task, Item};
        let zones = Zones::default();
        for status in [200, 409] {
            let (api, log) = stub(move |request, _| match request {
                "GET folders" => (
                    200,
                    json!([{"id":7,"type":"FOLDER","name":"Runs","children":[
                        {"id":41,"type":"Run","name":"Hills","description":"- 15m 90% Pace"},
                        {"id":42,"type":"Run","name":"Easy","description":"- 20m 70% Pace"}
                    ]}]),
                ),
                "PUT workouts/41" | "DELETE workouts/41" => (200, json!({})),
                "DELETE workouts/42" => (status, json!({})),
                _ => (404, json!({})),
            });
            let items: Vec<_> = api
                .library(&zones)
                .unwrap()
                .remove(0)
                .workouts
                .into_iter()
                .map(|event| Item {
                    folder: 7,
                    name: "Runs".into(),
                    event,
                })
                .collect();
            let mut stale = items.clone();
            stale[1].event.name = "Other".into();
            assert!(
                api.manage(&Task::Remove(stale), &zones)
                    .unwrap_err()
                    .to_string()
                    .contains("changed")
            );
            let mut renamed = items[0].event.clone();
            renamed.name = "Climbs".into();
            api.manage(&Task::Update(vec![(items[0].clone(), renamed)]), &zones)
                .unwrap();
            let result = api.manage(&Task::Remove(items), &zones);
            if status == 409 {
                assert!(result.unwrap_err().to_string().contains("Confirmed 1/2"));
            } else {
                assert!(result.unwrap().contains("Deleted 2"));
            }
            let log = log.lock().unwrap();
            assert_eq!(
                log.iter().map(|(r, _)| r.as_str()).collect::<Vec<_>>(),
                [
                    "GET folders",
                    "GET folders",
                    "GET folders",
                    "PUT workouts/41",
                    "GET folders",
                    "DELETE workouts/41",
                    "DELETE workouts/42"
                ]
            );
            assert_eq!(log[3].1, json!({"name":"Climbs"}));
        }
    }

    #[test]
    fn templates_are_saved_in_a_folder_a_new_one_or_over_another() {
        let (api, log) = stub(|request, _| match request {
            "POST folders" => (200, json!({"id": 12})),
            _ => (200, json!({"id": 1})),
        });
        let save = |place| {
            let mut event = event(5, 4, "Easy");
            event.extra.insert("color".into(), json!("red"));
            api.save(&Saving { event, place }).unwrap();
        };
        save(Place::Folder(7));
        save(Place::NewFolder("Mine".into()));
        save(Place::Over(3));
        let log = log.lock().unwrap();
        let asked: Vec<&str> = log.iter().map(|(request, _)| request.as_str()).collect();
        assert_eq!(
            asked,
            [
                "POST workouts",
                "POST folders",
                "POST workouts",
                "PUT workouts/3"
            ]
        );
        let body = &log[0].1;
        assert_eq!(
            (&body["folder_id"], &body["color"]),
            (&json!(7), &json!("red"))
        );
        let dated = body.get("start_date_local").or(body.get("category"));
        assert_eq!(dated, None, "a template has no day");
        assert_eq!(log[1].1, json!({"type": "FOLDER", "name": "Mine"}));
        assert_eq!(log[2].1["folder_id"], 12);
        let body = &log[3].1;
        assert_eq!(body.get("folder_id"), None, "it stays where it is");
        assert_eq!(body.get("tags"), Some(&Value::Null));
    }

    #[test]
    fn sends_creates_then_updates_then_deletes() {
        let (changes, id) = changes();
        let (api, log) = stub(move |request, _| match request {
            r if r.starts_with("POST") => {
                let mut made = raw(9, 7, "Copy", "b");
                made["external_id"] = json!(id);
                (200, json!([made]))
            }
            "PUT events/2" => (200, raw(2, 6, "Sub-T", "b")),
            _ => (200, json!({"eventsDeleted": 1})),
        });
        let mut steps = Vec::new();
        let outcome = api.send(&changes, &Zones::default(), |n| steps.push(n));
        assert_eq!((outcome.error, steps), (None, vec![1, 2, 3]));
        assert_eq!(
            outcome.sent[0].1.now.as_ref().unwrap().key,
            PlanKey::Sent(9)
        );
        let log = log.lock().unwrap();
        assert_eq!(log[0].0, "POST events/bulk?upsert=true");
        assert_eq!(log[0].1[0]["external_id"], json!(id));
        assert_eq!(
            log[1],
            (
                "PUT events/2".into(),
                json!({"start_date_local": "2026-12-06T00:00:00"})
            ),
            "a move sends the date alone"
        );
        assert_eq!(
            log[2],
            ("PUT events/bulk-delete".into(), json!([{"id": 1}]))
        );
    }

    #[test]
    fn a_failure_keeps_what_was_sent_and_says_why() {
        let (changes, id) = changes();
        let (api, _) = stub(move |request, _| match request {
            r if r.starts_with("POST") => {
                let mut made = raw(9, 7, "Copy", "b");
                made["external_id"] = json!(id);
                (200, json!([made]))
            }
            _ => (422, json!({"status": 422, "error": "Event is locked"})),
        });
        let outcome = api.send(&changes, &Zones::default(), |_| ());
        assert_eq!(outcome.sent.len(), 1);
        assert_eq!(
            outcome.error.unwrap(),
            "Intervals.icu athlete/0/events/2: Event is locked"
        );
        let (api, _) = stub(|_, _| (401, json!({"error": "Unauthorized"})));
        let err = api.get::<Value>("athlete/0").unwrap_err();
        assert_eq!(err.to_string(), "Intervals.icu rejected the API key");
        let err = Api::new("http://127.0.0.1:1", "k").get::<Value>("athlete/0");
        let err = err.unwrap_err().to_string();
        assert!(err.starts_with("Couldn't reach Intervals.icu"), "{err}");
    }

    #[test]
    fn finds_what_changed_on_the_website_meanwhile() {
        let (changes, _) = changes();
        let (api, log) = stub(|request, _| match request {
            r if r.starts_with("GET events?") => (200, json!([raw(1, 4, "Easy", "a")])),
            _ => (200, raw(2, 20, "Sub-T 4x6m", "b")),
        });
        let found = api.conflicts(&changes, &Zones::default()).unwrap();
        assert_eq!(found.keys().collect::<Vec<_>>(), [&PlanKey::Sent(2)]);
        assert_eq!(
            found[&PlanKey::Sent(2)].as_ref().unwrap().name,
            "Sub-T 4x6m"
        );
        assert_eq!(
            log.lock().unwrap()[0].0,
            "GET events?oldest=2026-12-04&newest=2026-12-07"
        );
        let (api, _) = stub(|request, _| match request {
            r if r.starts_with("GET events?") => (200, json!([])),
            _ => (404, json!({"error": "Event not found"})),
        });
        let found = api.conflicts(&changes, &Zones::default()).unwrap();
        assert_eq!(
            found.len(),
            2,
            "a vanished delete must not be sent or recorded in the journal"
        );
        assert!(found[&PlanKey::Sent(2)].is_none());
    }
    #[test]
    fn stale_fields_and_vanished_deletes_block_the_entire_batch() {
        for changed in [Some(raw(1, 4, "Renamed", "a")), None] {
            let (mut changes, _) = changes();
            changes.remove(&PlanKey::Sent(2));
            let (api, log) = stub(move |request, _| {
                if request.starts_with("GET events?") {
                    (200, json!(changed.iter().collect::<Vec<_>>()))
                } else {
                    (404, json!({}))
                }
            });
            let out = api.send_checked(&changes, &Zones::default(), |_| {});
            assert!(out.error.is_some() && out.sent.is_empty());
            assert!(
                log.lock()
                    .unwrap()
                    .iter()
                    .all(|(r, _)| r.starts_with("GET "))
            );
        }
    }

    #[test]
    fn preflight_counts_destination_events_before_writing() {
        let (mut changes, _) = changes();
        changes.retain(|k, _| *k == PlanKey::Sent(2));
        let (api, log) = stub(|_, _| {
            let mut list = vec![raw(2, 5, "Sub-T", "a")];
            for i in 0..20 {
                let mut e = raw(i + 10, 6, "Other", "a");
                e["category"] = json!("NOTE");
                list.push(e);
            }
            (200, json!(list))
        });
        let result = api.send_checked(&changes, &Zones::default(), |_| {});
        assert!(result.error.unwrap().contains("2026-12-06 would exceed 20"));
        let requests = log.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert!(requests[0].0.ends_with("newest=2026-12-06"));
    }
    #[test]
    fn lost_create_response_requires_refresh_before_upsert() {
        let (mut changes, id) = changes();
        changes.retain(|k, _| *k == PlanKey::New(id));
        let (api, log) = stub(move |_, _| {
            let mut e = raw(9, 7, "Already created", "b");
            e["external_id"] = json!(id);
            e["paired_activity_id"] = json!("i99");
            (200, json!([e]))
        });
        let result = api.send_checked(&changes, &Zones::default(), |_| {});
        assert!(result.error.unwrap().contains("reconcile"));
        assert_eq!(log.lock().unwrap().len(), 1);
    }
    #[test]
    fn final_check_stops_writes_if_a_run_was_paired_after_review() {
        let (mut changes, _) = changes();
        changes.retain(|k, _| *k == PlanKey::Sent(1));
        let (api, log) = stub(|_, _| {
            let mut event = raw(1, 4, "Easy", "a");
            event["paired_activity_id"] = json!("i99");
            (200, json!([event]))
        });
        let out = api.send_checked(&changes, &Zones::default(), |_| {});
        assert!(out.error.is_some() && out.sent.is_empty());
        assert_eq!(log.lock().unwrap().len(), 1);
    }
    #[test]
    fn partial_creation_never_reaches_update_or_delete() {
        let (mut changes, id) = changes();
        let extra = PlanKey::New(Uuid::new_v4());
        changes.insert(
            extra,
            Change {
                base: None,
                now: Some(event(0, 8, "Second")),
            },
        );
        let (api, log) = stub(move |_, _| {
            let mut e = raw(30, 7, "Copy", "b");
            e["external_id"] = json!(id);
            (200, json!([e]))
        });
        let out = api.send(&changes, &Zones::default(), |_| {});
        assert_eq!(out.sent.len(), 1);
        assert_eq!(out.sent[0].0, PlanKey::New(id));
        assert!(out.error.is_some());
        assert_eq!(log.lock().unwrap().len(), 1);
    }
    #[test]
    fn deletion_acknowledgement_must_cover_the_batch() {
        let (mut changes, _) = changes();
        changes.retain(|k, _| *k == PlanKey::Sent(1));
        let (api, _) = stub(|_, _| (200, json!({"eventsDeleted":0})));
        let out = api.send(&changes, &Zones::default(), |_| {});
        assert!(out.error.is_some() && out.sent.is_empty());
    }
    #[test]
    fn empty_creation_response_keeps_the_draft() {
        let (api, _) = stub(|_, _| (200, json!([])));
        let (mut c, _) = changes();
        c.retain(|k, _| matches!(k, PlanKey::New(_)));
        let out = api.send(&c, &Zones::default(), |_| {});
        assert!(
            out.error.is_some(),
            "{} creations requested, {} confirmed, no error",
            c.len(),
            out.sent.len()
        );
    }
}
