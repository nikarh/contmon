//! `contmon import-healthmon`: the history kept by healthmon, contmon's predecessor, replayed into a new database.
//!
//! healthmon kept Docker's container events nearly as they came (start, die with its exit code, kill with its
//! signal, oom, create, rename, stop) and, on each recreation, the old and the new image. It kept no health checks
//! and no removals. Its conclusions (restart loops, which container a name belonged to) were often wrong, so they
//! aren't imported: its events are turned back into Docker's and replayed through contmon's own state, as if
//! contmon had watched them, with what contmon would have inspected made up from what healthmon knew:
//!
//! - a container's identity: the Compose project and service healthmon recorded for any of the names the container
//!   had (temporary and random names on the way to its own), else its last name;
//! - its image: from the recreation that created it, the one that replaced it, or healthmon's list of containers;
//! - its restarts by Docker: a start shortly after a die that wasn't asked for (no stopping signal, no stop);
//! - its removal: when a newer container of the same service started, or after its last event when it no longer
//!   exists (`--existing`, the containers there are now: their ids, and, when given, their names, Compose projects
//!   and services, and restart policies, for containers whose Compose identity healthmon didn't record).
//!
//! The imported containers are marked as such: the first comparison with Docker takes their configuration, image
//! and counters as they are, without reporting the difference as news.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::str::FromStr;

use sqlx::Row;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

use crate::db::{Db, Write};
use crate::identity;
use crate::model::{Actor, DockerEvent, Inspect};
use crate::monitor::materialize;
use crate::state::{Observation, Observed, Settings, State};
use crate::time::{now_ms, parse_rfc3339};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("healthmon's database: {0}")]
    Source(#[from] sqlx::Error),
    #[error("{0}")]
    Db(#[from] crate::db::Error),
    #[error("reading {0}: {1}")]
    Read(String, std::io::Error),
    #[error("the database already holds containers: import into a new one")]
    NotEmpty,
}

#[derive(Debug, Default)]
pub struct Summary {
    pub read: usize,
    pub containers: usize,
    pub tracked: usize,
    pub events: usize,
    pub from: Option<i64>,
    pub to: Option<i64>,
}

/// An event as healthmon kept it.
#[derive(Debug, Clone)]
struct Old {
    container: String,
    kind: String,
    reason: String,
    exit_code: Option<i64>,
    ts: i64,
    name: String,
    message: String,
    old_image: Option<String>,
    new_image: Option<String>,
    old_image_id: Option<String>,
    new_image_id: Option<String>,
}

/// A container as healthmon listed it.
#[derive(Debug, Clone)]
struct Listed {
    name: String,
    container: String,
    image: String,
    tag: String,
    image_id: String,
    role: String,
    project: String,
    service: String,
}

/// What a container was, as far as healthmon tells.
#[derive(Debug, Clone, Default)]
struct Known {
    /// Its last name (a replacement's temporary prefix left out).
    name: String,
    project: Option<String>,
    service: Option<String>,
    oneshot: bool,
    image: Option<(String, String)>,
}

/// A container as the replay makes it up: what an inspect would have said.
#[derive(Debug, Clone)]
struct Fake {
    inspect: Inspect,
    /// A stopping signal or a stop since the last start.
    asked: bool,
    asked_at: i64,
    /// Its last die, and whether it was asked for.
    died: Option<(i64, bool)>,
    oom: bool,
    destroyed: bool,
}

/// How long after a die a start is Docker's restart: its backoff doesn't wait longer than a minute.
const RESTART_WITHIN: i64 = 2 * 60_000;
/// A stopping signal this long before a die asked for it.
const ASKED_WITHIN: i64 = 5 * 60_000;
const TICK: i64 = 15_000;

fn renamed(message: &str) -> Option<(String, String)> {
    let rest = message.strip_prefix("Container renamed ")?;
    let (old, new) = rest.split_once(" -> ")?;
    Some((
        old.trim().trim_start_matches('/').to_owned(),
        new.trim().trim_start_matches('/').to_owned(),
    ))
}

/// A name without Compose's `<old id>_` of a replacement.
fn base(name: &str) -> &str {
    if identity::is_transient_name(name) {
        name.split_once('_').map_or(name, |(_, rest)| rest)
    } else {
        name
    }
}

/// A repository with its tag, as healthmon kept them apart.
fn reference(image: &str, tag: &str) -> String {
    if tag.is_empty() || image.contains('@') {
        image.to_owned()
    } else {
        format!("{image}:{tag}")
    }
}

async fn read(path: &Path) -> Result<(Vec<Old>, Vec<Listed>), Error> {
    let options = SqliteConnectOptions::from_str("sqlite://")?
        .filename(path)
        .read_only(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?;
    let events = sqlx::query(
        "SELECT id, container_id, event_type, COALESCE(reason, '') AS reason, exit_code, ts,
                COALESCE(NULLIF(parsed_container_name, ''), container_name) AS name, message,
                old_image, new_image, old_image_id, new_image_id
         FROM events ORDER BY id",
    )
    .fetch_all(&pool)
    .await?
    .into_iter()
    .filter_map(|r| {
        let ts: String = r.try_get("ts").ok()?;
        Some(Old {
            container: r.try_get("container_id").ok()?,
            kind: r.try_get("event_type").ok()?,
            reason: r.try_get("reason").ok()?,
            exit_code: r.try_get("exit_code").ok()?,
            ts: parse_rfc3339(&ts)?,
            name: r.try_get("name").ok()?,
            message: r.try_get("message").ok()?,
            old_image: r.try_get("old_image").ok()?,
            new_image: r.try_get("new_image").ok()?,
            old_image_id: r.try_get("old_image_id").ok()?,
            new_image_id: r.try_get("new_image_id").ok()?,
        })
    })
    .collect();
    let listed = sqlx::query(
        "SELECT container_id, image, image_tag, image_id, role, compose_project, compose_service, name
         FROM containers",
    )
    .fetch_all(&pool)
    .await?
    .into_iter()
    .filter_map(|r| {
        Some(Listed {
            name: r.try_get("name").ok()?,
            container: r.try_get("container_id").ok()?,
            image: r.try_get("image").ok()?,
            tag: r.try_get("image_tag").ok()?,
            image_id: r.try_get("image_id").ok()?,
            role: r.try_get("role").ok()?,
            project: r.try_get("compose_project").ok()?,
            service: r.try_get("compose_service").ok()?,
        })
    })
    .collect();
    pool.close().await;
    Ok((events, listed))
}

/// Who each container was: its names in order, matched against healthmon's list.
fn identify(events: &[Old], listed: &[Listed]) -> HashMap<String, Known> {
    // By name: Compose's identity and the role; by container: the image it ran.
    let mut by_name: HashMap<&str, &Listed> = HashMap::new();
    let mut by_container: HashMap<&str, &Listed> = HashMap::new();
    for l in listed {
        by_name.insert(l.name.as_str(), l);
        if !l.image_id.is_empty() {
            by_container.insert(l.container.as_str(), l);
        }
    }
    let mut names: HashMap<&str, Vec<String>> = HashMap::new();
    for e in events {
        let list = names.entry(e.container.as_str()).or_default();
        if e.kind == "renamed"
            && let Some((old, new)) = renamed(&e.message)
        {
            if list.is_empty() {
                list.push(old);
            }
            list.push(new);
        } else if list.last() != Some(&e.name) {
            list.push(e.name.clone());
        }
    }
    let mut out = HashMap::new();
    for (container, names) in names {
        let compose = names
            .iter()
            .filter_map(|n| by_name.get(base(n)))
            .find(|l| !l.project.is_empty() && !l.service.is_empty());
        let last = names.last().map_or("", |n| base(n));
        let role_source = compose.copied().or_else(|| by_name.get(last).copied());
        let image = by_container
            .get(container)
            .filter(|l| !l.image_id.is_empty())
            .map(|l| (reference(&l.image, &l.tag), l.image_id.clone()));
        out.insert(
            container.to_owned(),
            Known {
                name: last.to_owned(),
                project: compose.map(|l| l.project.clone()),
                service: compose.map(|l| l.service.clone()),
                oneshot: role_source.is_some_and(|l| l.role == "task"),
                image,
            },
        );
    }
    out
}

/// The images healthmon's recreations name: the new one is the new container's, the old one the container's
/// before it, of the same service.
fn images(
    events: &[Old],
    known: &mut HashMap<String, Known>,
    listed: &[Listed],
    names: &HashMap<String, String>,
) {
    let tags: HashMap<&str, &str> = listed
        .iter()
        .map(|l| (l.image.as_str(), l.tag.as_str()))
        .collect();
    let tagged = |image: &str| reference(image, tags.get(image).copied().unwrap_or(""));
    // The container each service had last, seen by any of its events.
    let mut last_seen: HashMap<String, String> = HashMap::new();
    for e in events {
        let Some(key) = names.get(&e.container) else {
            continue;
        };
        match e.kind.as_str() {
            "image_changed" | "recreated" => {
                if let (Some(image), Some(id)) = (&e.new_image, &e.new_image_id)
                    && let Some(k) = known.get_mut(&e.container)
                {
                    k.image = Some((tagged(image), id.clone()));
                }
                if let (Some(image), Some(id), Some(previous)) =
                    (&e.old_image, &e.old_image_id, last_seen.get(key))
                    && previous != &e.container
                    && let Some(k) = known.get_mut(previous)
                    && k.image.is_none()
                {
                    k.image = Some((tagged(image), id.clone()));
                }
            }
            _ => {
                last_seen.insert(key.clone(), e.container.clone());
            }
        }
    }
}

struct Replay {
    state: State,
    db: Db,
    pending: Vec<Write>,
    fakes: HashMap<String, Fake>,
    /// The containers of each identity, in creation order.
    members: HashMap<String, Vec<String>>,
    next_tick: i64,
    events: usize,
    /// Without the list of existing containers: a service's older containers are gone once a newer one starts.
    replaced_on_start: bool,
}

impl Replay {
    async fn flush(&mut self, force: bool) -> Result<(), Error> {
        if self.pending.len() >= 5000 || (force && !self.pending.is_empty()) {
            let writes = std::mem::take(&mut self.pending);
            self.events += self.db.write(writes).await?.len();
        }
        Ok(())
    }

    async fn observe(&mut self, observation: Observation, at: i64) -> Result<(), Error> {
        let fx = self.state.apply(observation, at);
        let (writes, _) = materialize(&mut self.state, fx);
        self.pending.extend(writes);
        self.flush(false).await
    }

    /// Time passes up to `until`: loops heal and removals are reported when they would have been.
    async fn tick_until(&mut self, until: i64) -> Result<(), Error> {
        while self.next_tick < until {
            let waiting = self.state.slots.values().any(|s| {
                s.loop_since.is_some() || (s.empty_since.is_some() && !s.removal_reported)
            });
            if !waiting {
                self.next_tick = until;
                break;
            }
            let at = self.next_tick;
            self.observe(Observation::Tick, at).await?;
            self.next_tick += TICK;
        }
        Ok(())
    }

    async fn docker(
        &mut self,
        container: &str,
        action: &str,
        attributes: &[(&str, String)],
        at: i64,
    ) -> Result<(), Error> {
        let fake = self.fakes.get(container);
        let inspect = fake
            .filter(|f| !f.destroyed || action == "destroy")
            .map(|f| f.inspect.clone());
        let mut attrs = inspect.as_ref().map_or_default(|i| i.config.labels.clone());
        if let Some(i) = &inspect {
            attrs.insert("name".into(), i.name().to_owned());
        }
        for (k, v) in attributes {
            attrs.insert((*k).to_owned(), v.clone());
        }
        let event = DockerEvent {
            kind: "container".into(),
            action: action.into(),
            actor: Actor {
                id: container.to_owned(),
                attributes: attrs,
            },
            time_nano: at * 1_000_000,
        };
        let observed = Observed {
            inspect: if action == "destroy" { None } else { inspect },
            image: None,
        };
        self.observe(Observation::Event(event, observed), at).await
    }

    fn fake(&mut self, container: &str, name: &str, known: &Known, at: i64) -> &mut Fake {
        let key = match (&known.project, &known.service) {
            (Some(p), Some(s)) => format!("compose:{p}/{s}"),
            _ => format!("name:{name}"),
        };
        if !self.fakes.contains_key(container) {
            self.members
                .entry(key)
                .or_default()
                .push(container.to_owned());
        }
        self.fakes.entry(container.to_owned()).or_insert_with(|| {
            let mut inspect = Inspect {
                id: container.to_owned(),
                name: format!("/{name}"),
                created: crate::time::format_rfc3339(at),
                ..Inspect::default()
            };
            if let (Some(project), Some(service)) = (&known.project, &known.service) {
                let labels = &mut inspect.config.labels;
                labels.insert(identity::PROJECT.into(), project.clone());
                labels.insert(identity::SERVICE.into(), service.clone());
                labels.insert("com.docker.compose.container-number".into(), "1".into());
            }
            if let Some((reference, id)) = &known.image {
                inspect.config.image.clone_from(reference);
                inspect.image.clone_from(id);
            }
            inspect.host_config.restart_policy.name = if known.oneshot {
                "no"
            } else {
                "unless-stopped"
            }
            .into();
            inspect.state.status = "created".into();
            Fake {
                inspect,
                asked: false,
                asked_at: 0,
                died: None,
                oom: false,
                destroyed: false,
            }
        })
    }

    fn key_of(&self, container: &str) -> Option<String> {
        self.members
            .iter()
            .find(|(_, ids)| ids.iter().any(|i| i == container))
            .map(|(k, _)| k.clone())
    }

    /// Before a container of a service starts, the service's older containers that don't run are gone: Compose and
    /// updaters remove them on the way.
    async fn remove_replaced(&mut self, container: &str, at: i64) -> Result<(), Error> {
        let Some(key) = self.key_of(container) else {
            return Ok(());
        };
        let older: Vec<String> = self.members.get(&key).map_or_default(|ids| {
            ids.iter()
                .take_while(|i| *i != container)
                .cloned()
                .collect()
        });
        for id in older {
            let gone = self
                .fakes
                .get(&id)
                .is_some_and(|f| !f.destroyed && f.inspect.state.status != "running");
            if gone {
                self.destroy(&id, at).await?;
            }
        }
        Ok(())
    }

    async fn destroy(&mut self, container: &str, at: i64) -> Result<(), Error> {
        if self.fakes.get(container).is_none_or(|f| f.destroyed) {
            return Ok(());
        }
        self.docker(container, "destroy", &[], at).await?;
        if let Some(f) = self.fakes.get_mut(container) {
            f.destroyed = true;
        }
        Ok(())
    }

    async fn event(&mut self, e: &Old, known: &Known) -> Result<(), Error> {
        let at = e.ts;
        self.tick_until(at).await?;
        let created = self.fakes.contains_key(&e.container);
        if self.fakes.get(&e.container).is_some_and(|f| f.destroyed) {
            return Ok(());
        }
        let first_name = match e.kind.as_str() {
            "renamed" => renamed(&e.message).map_or_else(|| e.name.clone(), |(old, _)| old),
            _ => e.name.clone(),
        };
        let fake = self.fake(&e.container, &first_name, known, at);
        match (e.kind.as_str(), e.reason.as_str()) {
            ("created", _) => {
                if created {
                    return Ok(());
                }
                self.docker(&e.container, "create", &[], at).await?;
            }
            ("started", _) => {
                let restarted = fake
                    .died
                    .is_some_and(|(died, asked)| !asked && at - died <= RESTART_WITHIN)
                    && fake.inspect.host_config.restart_policy.name != "no";
                if restarted {
                    fake.inspect.restart_count += 1;
                }
                fake.died = None;
                fake.asked = false;
                fake.oom = false;
                let s = &mut fake.inspect.state;
                s.status = "running".into();
                s.running = true;
                s.oom_killed = false;
                s.started_at = crate::time::format_rfc3339(at);
                if self.replaced_on_start {
                    self.remove_replaced(&e.container, at).await?;
                }
                self.docker(&e.container, "start", &[], at).await?;
            }
            ("signal", reason) => {
                let signal = reason.trim_start_matches("signal_").to_owned();
                if matches!(signal.as_str(), "2" | "3" | "9" | "15") {
                    fake.asked = true;
                    fake.asked_at = at;
                }
                self.docker(&e.container, "kill", &[("signal", signal)], at)
                    .await?;
            }
            ("restart", "oom") => {
                fake.oom = true;
                fake.inspect.state.oom_killed = true;
                self.docker(&e.container, "oom", &[], at).await?;
            }
            // A manual `docker restart`: its start isn't Docker's restart.
            ("restart", "restart") => {
                fake.asked = true;
                fake.asked_at = at;
                fake.died = fake.died.map(|(t, _)| (t, true));
            }
            // A die: healthmon called it a restart, or a stop when one was asked for.
            ("restart", "die") | ("stopped", _) if e.exit_code.is_some() => {
                let code = e.exit_code.unwrap_or(0);
                let asked = fake.asked && at - fake.asked_at <= ASKED_WITHIN;
                fake.died = Some((at, asked));
                fake.asked = false;
                let s = &mut fake.inspect.state;
                s.status = "exited".into();
                s.running = false;
                s.exit_code = code;
                s.oom_killed = fake.oom;
                s.finished_at = crate::time::format_rfc3339(at);
                self.docker(&e.container, "die", &[("exitCode", code.to_string())], at)
                    .await?;
            }
            ("stopped", _) => {
                fake.asked = true;
                fake.asked_at = at;
                self.docker(&e.container, "stop", &[], at).await?;
            }
            ("renamed", _) => {
                if let Some((old, new)) = renamed(&e.message) {
                    fake.inspect.name = format!("/{new}");
                    self.docker(
                        &e.container,
                        "rename",
                        &[("oldName", format!("/{old}"))],
                        at,
                    )
                    .await?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

/// Containers to remove, by the index of the event they are removed before or after.
type Removals<'a> = HashMap<usize, Vec<&'a str>>;

/// When each container that is gone now was removed, as event indices to remove it before or after.
///
/// healthmon missed events while it was down (as when it was updated itself), so a container's last event is often
/// not the end of it: one replaced by a newer container of its service was removed when that one appeared; the last
/// of a service, after its last event (unless its service has a container now that healthmon never saw, whose
/// arrival the first comparison with Docker sees).
fn plan_removals<'a>(
    events: &'a [Old],
    known: &HashMap<String, Known>,
    existing: Option<&HashSet<String>>,
    replaced: &HashSet<String>,
) -> (Removals<'a>, Removals<'a>) {
    let service_of = |id: &str| {
        known.get(id).map(|k| match (&k.project, &k.service) {
            (Some(p), Some(s)) => format!("compose:{p}/{s}"),
            _ => format!("name:{}", k.name),
        })
    };
    let mut first_index: Vec<(usize, &str)> = Vec::new();
    let mut last_index: HashMap<&str, usize> = HashMap::new();
    for (i, e) in events.iter().enumerate() {
        if !last_index.contains_key(e.container.as_str()) {
            first_index.push((i, e.container.as_str()));
        }
        last_index.insert(e.container.as_str(), i);
    }
    let mut removals_before: HashMap<usize, Vec<&str>> = HashMap::new();
    let mut removals_after: HashMap<usize, Vec<&str>> = HashMap::new();
    if let Some(ids) = existing {
        let mut by_service: HashMap<String, Vec<(usize, &str)>> = HashMap::new();
        for (i, id) in &first_index {
            if let Some(service) = service_of(id) {
                by_service.entry(service).or_default().push((*i, id));
            }
        }
        for (service, containers) in &by_service {
            for (n, (_, id)) in containers.iter().enumerate() {
                if ids.contains(*id) {
                    continue;
                }
                if let Some((next, _)) = containers.get(n + 1) {
                    removals_before.entry(*next).or_default().push(id);
                } else if !replaced.contains(service)
                    && let Some(last) = last_index.get(id)
                {
                    removals_after.entry(*last).or_default().push(id);
                }
            }
        }
    }
    (removals_before, removals_after)
}

/// The containers there are now, one per line: `id [name project service restart-policy]`, as
/// `docker inspect --format '{{.Id}} {{.Name}} {{index .Config.Labels "com.docker.compose.project"}}
/// {{index .Config.Labels "com.docker.compose.service"}} {{.HostConfig.RestartPolicy.Name}}'` prints them.
fn parse_existing(text: &str, listed: &[Listed]) -> (HashSet<String>, Vec<Listed>) {
    let mut ids = HashSet::new();
    let mut more = Vec::new();
    for line in text.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        let Some(id) = words.first() else {
            continue;
        };
        ids.insert((*id).to_owned());
        if let [_, name, project, service, policy] = words.as_slice() {
            let name = name.trim_start_matches('/');
            let role = listed.iter().find(|l| l.name == name).map_or_else(
                || if *policy == "no" { "task" } else { "service" }.to_owned(),
                |l| l.role.clone(),
            );
            more.push(Listed {
                name: name.to_owned(),
                container: (*id).to_owned(),
                image: String::new(),
                tag: String::new(),
                image_id: String::new(),
                role,
                project: (*project).to_owned(),
                service: (*service).to_owned(),
            });
        }
    }
    (ids, more)
}

/// Imports healthmon's database into contmon's at `target`, which must hold nothing yet. `existing` lists the
/// containers there are now (see [`parse_existing`]): the others are removed after their last event.
pub async fn run(
    source: &Path,
    existing: Option<&Path>,
    target: &Path,
    settings: Settings,
) -> Result<Summary, Error> {
    let db = Db::open(target).await?;
    if !db.load().await?.slots.is_empty() {
        return Err(Error::NotEmpty);
    }
    let (events, mut listed) = read(source).await?;
    let existing: Option<HashSet<String>> = match existing {
        Some(path) => {
            let text = std::fs::read_to_string(path)
                .map_err(|e| Error::Read(path.display().to_string(), e))?;
            let (ids, more) = parse_existing(&text, &listed);
            listed.extend(more);
            Some(ids)
        }
        None => None,
    };
    let mut known = identify(&events, &listed);
    let keys: HashMap<String, String> = known
        .iter()
        .map(|(id, k)| {
            let key = match (&k.project, &k.service) {
                (Some(p), Some(s)) => format!("compose:{p}/{s}"),
                _ => format!("container:{id}"),
            };
            (id.clone(), key)
        })
        .collect();
    images(&events, &mut known, &listed, &keys);

    // Services with a container healthmon never saw (created after its last event): their containers that are gone
    // now were replaced, which the first comparison with Docker sees. They aren't removed here.
    let seen: HashSet<&str> = events.iter().map(|e| e.container.as_str()).collect();
    let replaced: HashSet<String> = listed
        .iter()
        .filter(|l| {
            existing
                .as_ref()
                .is_some_and(|ids| ids.contains(&l.container))
                && !seen.contains(l.container.as_str())
                && !l.project.is_empty()
        })
        .map(|l| format!("compose:{}/{}", l.project, l.service))
        .collect();
    let (removals_before, removals_after) =
        plan_removals(&events, &known, existing.as_ref(), &replaced);
    let mut state = State::new(settings);
    state.importing = true;
    let mut replay = Replay {
        state,
        db,
        pending: Vec::new(),
        fakes: HashMap::new(),
        members: HashMap::new(),
        next_tick: events.first().map_or(0, |e| e.ts),
        events: 0,
        replaced_on_start: existing.is_none(),
    };
    for (i, e) in events.iter().enumerate() {
        for id in removals_before.get(&i).into_iter().flatten() {
            replay.destroy(id, e.ts).await?;
        }
        let k = known.get(&e.container).cloned().unwrap_or_default();
        replay.event(e, &k).await?;
        for id in removals_after.get(&i).into_iter().flatten() {
            replay.destroy(id, e.ts + 1000).await?;
        }
    }
    let now = now_ms();
    replay.tick_until(now).await?;
    replay.observe(Observation::Tick, now).await?;
    replay.flush(true).await?;
    replay.db.set_meta("heartbeat", &now.to_string()).await?;
    replay.db.set_meta("imported", "healthmon").await?;
    Ok(Summary {
        read: events.len(),
        containers: replay.fakes.len(),
        tracked: replay.state.slots.len(),
        events: replay.events,
        from: events.first().map(|e| e.ts),
        to: events.last().map(|e| e.ts),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(
            renamed("Container renamed 4c2e9d1a7b3f_blog -> blog"),
            Some(("4c2e9d1a7b3f_blog".into(), "blog".into()))
        );
        assert_eq!(base("4c2e9d1a7b3f_blog"), "blog");
        assert_eq!(base("vibrant_lovelace"), "vibrant_lovelace");
        assert_eq!(reference("ghcr.io/a/b", "main"), "ghcr.io/a/b:main");
    }

    /// A healthmon database with a recreation by an updater, a restart loop and a service removed long ago.
    /// Container, healthmon's type and reason, time, exit code, name, message.
    type Row<'a> = (
        &'a str,
        &'a str,
        &'a str,
        &'a str,
        Option<i64>,
        &'a str,
        &'a str,
    );

    #[expect(clippy::too_many_lines, reason = "test data")]
    async fn healthmon(path: &Path) {
        let options = SqliteConnectOptions::from_str("sqlite://")
            .unwrap()
            .filename(path)
            .create_if_missing(true);
        let pool = SqlitePoolOptions::new()
            .connect_with(options)
            .await
            .unwrap();
        for sql in [
            "CREATE TABLE containers (id INTEGER PRIMARY KEY, name TEXT, container_id TEXT, image TEXT,
                image_tag TEXT, image_id TEXT, role TEXT, compose_project TEXT, compose_service TEXT)",
            "CREATE TABLE events (id INTEGER PRIMARY KEY, container_pk INTEGER, container_name TEXT,
                container_id TEXT, event_type TEXT, severity TEXT, message TEXT, ts TEXT, old_image TEXT,
                new_image TEXT, old_image_id TEXT, new_image_id TEXT, reason TEXT, details TEXT,
                exit_code INTEGER, parsed_container_name TEXT)",
            "INSERT INTO containers VALUES
                (1, 'app', 'new', 'example/app', 'main', 'sha256:i2', 'service', 'site', 'app'),
                (2, 'gone', 'g1', 'example/gone', 'latest', 'sha256:g', 'service', 'site', 'gone'),
                (3, 'init', 'i1', 'alpine', 'latest', 'sha256:a', 'task', 'site', 'init')",
        ] {
            sqlx::query(sql).execute(&pool).await.unwrap();
        }
        let rows: &[Row] = &[
            (
                "old",
                "started",
                "start",
                "2026-01-01T00:00:00Z",
                None,
                "app",
                "",
            ),
            // Three crashes Docker restarted from: a loop.
            (
                "old",
                "restart",
                "die",
                "2026-01-01T00:01:00Z",
                Some(1),
                "app",
                "",
            ),
            (
                "old",
                "started",
                "start",
                "2026-01-01T00:01:01Z",
                None,
                "app",
                "",
            ),
            (
                "old",
                "restart",
                "die",
                "2026-01-01T00:01:10Z",
                Some(1),
                "app",
                "",
            ),
            (
                "old",
                "started",
                "start",
                "2026-01-01T00:01:11Z",
                None,
                "app",
                "",
            ),
            (
                "old",
                "restart",
                "die",
                "2026-01-01T00:01:20Z",
                Some(1),
                "app",
                "",
            ),
            (
                "old",
                "started",
                "start",
                "2026-01-01T00:01:22Z",
                None,
                "app",
                "",
            ),
            (
                "i1",
                "created",
                "create",
                "2026-01-01T00:02:00Z",
                None,
                "init",
                "",
            ),
            (
                "i1",
                "started",
                "start",
                "2026-01-01T00:02:00Z",
                None,
                "init",
                "",
            ),
            (
                "i1",
                "stopped",
                "stop",
                "2026-01-01T00:02:01Z",
                Some(0),
                "init",
                "",
            ),
            (
                "g1",
                "started",
                "start",
                "2026-01-01T00:03:00Z",
                None,
                "gone",
                "",
            ),
            // An update a day later: stopped, a new container under a random name, renamed, started.
            (
                "old",
                "signal",
                "signal_15",
                "2026-01-02T04:00:00Z",
                None,
                "app",
                "",
            ),
            (
                "old",
                "stopped",
                "stop",
                "2026-01-02T04:00:01Z",
                None,
                "app",
                "",
            ),
            (
                "old",
                "restart",
                "die",
                "2026-01-02T04:00:01Z",
                Some(0),
                "app",
                "",
            ),
            (
                "new",
                "image_changed",
                "recreate",
                "2026-01-02T04:00:02Z",
                None,
                "zealous_turing",
                "images",
            ),
            (
                "new",
                "created",
                "create",
                "2026-01-02T04:00:02Z",
                None,
                "zealous_turing",
                "",
            ),
            (
                "new",
                "renamed",
                "rename",
                "2026-01-02T04:00:02Z",
                None,
                "app",
                "Container renamed zealous_turing -> app",
            ),
            (
                "new",
                "started",
                "start",
                "2026-01-02T04:00:03Z",
                None,
                "app",
                "",
            ),
        ];
        for (i, (container, kind, reason, ts, code, name, message)) in rows.iter().enumerate() {
            let images = *message == "images";
            sqlx::query(
                "INSERT INTO events (id, container_pk, container_name, container_id, event_type, severity, message,
                    ts, reason, exit_code, parsed_container_name, old_image, new_image, old_image_id, new_image_id)
                 VALUES (?, 1, ?, ?, ?, 'blue', ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(i64::try_from(i).unwrap() + 1)
            .bind(*name)
            .bind(*container)
            .bind(*kind)
            .bind(if images { "Image changed" } else { message })
            .bind(*ts)
            .bind(*reason)
            .bind(*code)
            .bind(*name)
            .bind(images.then_some("example/app"))
            .bind(images.then_some("example/app"))
            .bind(images.then_some("sha256:i1"))
            .bind(images.then_some("sha256:i2"))
            .execute(&pool)
            .await
            .unwrap();
        }
        pool.close().await;
    }

    #[tokio::test]
    async fn replays_healthmon() {
        let dir = std::env::temp_dir().join(format!("contmon-import-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("healthmon.db");
        let target = dir.join("contmon.db");
        let existing = dir.join("existing.txt");
        let _ = std::fs::remove_file(&source);
        let _ = std::fs::remove_file(&target);
        healthmon(&source).await;
        std::fs::write(&existing, "new /app site app unless-stopped\ni1\n").unwrap();

        let summary = run(&source, Some(&existing), &target, Settings::default())
            .await
            .unwrap();
        assert_eq!(summary.tracked, 3, "{summary:?}");

        let db = Db::open(&target).await.unwrap();
        let loaded = db.load().await.unwrap();
        let slot = |key: &str| loaded.slots.iter().find(|s| s.key == key).unwrap().clone();
        let app = slot("compose:site/app");
        assert_eq!(app.name, "app");
        assert_eq!(app.containers, ["new"]);
        let init = slot("compose:site/init");
        assert_eq!(init.role, identity::Role::Oneshot);
        assert_eq!(init.status, crate::state::Status::Completed);
        let gone = slot("compose:site/gone");
        assert_eq!(gone.status, crate::state::Status::Absent);
        assert!(loaded.containers.iter().all(|c| c.imported));

        let events = db
            .events(&crate::db::EventQuery {
                slot: Some(app.id),
                limit: 100,
                ..Default::default()
            })
            .await
            .unwrap();
        let kinds: Vec<&str> = events.iter().rev().map(|e| e.kind.as_str()).collect();
        assert_eq!(
            kinds,
            [
                "created",
                "started",
                "exited",
                "restarted",
                "exited",
                "restarted",
                "exited",
                "restarted",
                "loopStarted",
                "loopEnded",
                "exited",
                "imageUpdated",
                "started"
            ]
        );
        let update = events.iter().find(|e| e.kind == "imageUpdated").unwrap();
        assert!(update.data.contains("sha256:i1"), "{}", update.data);
        let stop = events
            .iter()
            .find(|e| e.kind == "exited" && e.ts > 1_767_225_600_000 + 86_400_000);
        assert_eq!(stop.unwrap().severity, "info");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
