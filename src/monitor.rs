//! Follows Docker: its events as they come, a full comparison when (re)connected and every few minutes, and the
//! passing of time. Each observation goes through the state ([`crate::state`]); what it yields is saved and pushed
//! to the UI.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use tokio::sync::{broadcast, mpsc};

use crate::db::{Db, EventRow, Write};
use crate::docker::{self, Docker};
use crate::model::{DockerEvent, Inspect};
use crate::notify::{self, Notifier};
use crate::state::{Effect, ImageInfo, Kind, Observation, Observed, Severity, State, split_ref};
use crate::time::now_ms;

const TICK: Duration = Duration::from_secs(15);
const SYNC_EVERY: i64 = 5 * 60_000;
const UPDATES_EVERY: i64 = 30 * 60_000;
/// After an image is pulled or tagged, the tags are checked once things settled (a pull of a whole project tags
/// one image after another).
const UPDATES_AFTER_PULL: i64 = 10_000;
const HEARTBEAT_EVERY: i64 = 60_000;
const PRUNE_EVERY: i64 = 6 * 3_600_000;
const MAX_BACKOFF: Duration = Duration::from_secs(60);

/// What changed, for the UI: the tracked containers and the new events.
#[derive(Debug, Clone)]
pub struct Live {
    pub slots: Vec<i64>,
    pub events: Vec<EventRow>,
}

#[derive(Debug, Clone, Default)]
pub struct DockerStatus {
    pub connected: bool,
    /// The host's name, as Docker knows it.
    pub host: String,
    pub version: String,
    /// Why it isn't connected.
    pub error: Option<String>,
    /// Since when connected (or not).
    pub since: i64,
}

pub struct Shared {
    pub state: RwLock<State>,
    pub db: Db,
    pub live: broadcast::Sender<Live>,
    pub docker: RwLock<DockerStatus>,
    pub retention: i64,
    pub notifier: Option<Notifier>,
}

impl Shared {
    pub fn new(state: State, db: Db, retention: i64, notifier: Option<Notifier>) -> Self {
        Self {
            state: RwLock::new(state),
            db,
            live: broadcast::channel(256).0,
            docker: RwLock::new(DockerStatus::default()),
            retention,
            notifier,
        }
    }

    /// Applies an observation, saves what it yields and tells the UI.
    pub async fn observe(&self, observation: Observation) {
        let now = now_ms();
        let (writes, slots) = {
            let Ok(mut state) = self.state.write() else {
                return;
            };
            let fx = state.apply(observation, now);
            materialize(&mut state, fx)
        };
        self.persist(writes, slots).await;
    }

    pub async fn persist(&self, writes: Vec<Write>, slots: Vec<i64>) {
        if writes.is_empty() {
            return;
        }
        match self.db.write(writes).await {
            Ok(events) => {
                self.notify(&events);
                if !slots.is_empty() || !events.is_empty() {
                    let _ = self.live.send(Live { slots, events });
                }
            }
            Err(e) => tracing::error!(error = %e, "Saving failed"),
        }
    }

    /// Alerts for the events just saved: only events derived anew are, so what was known before isn't sent again.
    fn notify(&self, events: &[EventRow]) {
        let Some(notifier) = &self.notifier else {
            return;
        };
        if events.is_empty() {
            return;
        }
        let host = self.docker.read().map_or_default(|d| d.host.clone());
        let Ok(state) = self.state.read() else {
            return;
        };
        for row in events {
            let Some(kind) = Kind::parse(&row.kind) else {
                continue;
            };
            let Some(slot) = state.slots.get(&row.slot) else {
                continue;
            };
            let data = serde_json::from_str(&row.data).unwrap_or_default();
            // The labels of the event's container, else of the newest one.
            let labels = row
                .container
                .as_ref()
                .and_then(|id| state.containers.get(id))
                .map(|c| &c.snapshot.labels)
                .or_else(|| slot.last.as_ref().map(|l| &l.snapshot.labels));
            let event = notify::Event {
                kind,
                severity: Severity::parse(&row.severity),
                message: &row.message,
                data: &data,
            };
            if let Some(notice) = notify::notice(&notifier.settings, event, slot, labels, &host) {
                notifier.send(notice);
            }
        }
    }

    /// Nothing is known from `at` on: contmon wasn't running, or Docker can't be reached.
    pub async fn unknown_since(&self, at: i64) {
        let (writes, slots) = {
            let Ok(mut state) = self.state.write() else {
                return;
            };
            let fx = state.unknown_since(at);
            materialize(&mut state, fx)
        };
        self.persist(writes, slots).await;
    }

    fn set_docker(&self, status: DockerStatus) {
        if let Ok(mut docker) = self.docker.write() {
            *docker = status;
        }
    }
}

/// Turns effects into writes, with the data as it is now (each slot and container once).
pub fn materialize(state: &mut State, fx: Vec<Effect>) -> (Vec<Write>, Vec<i64>) {
    let mut writes = Vec::new();
    let mut slots = Vec::new();
    let mut containers = Vec::new();
    let mut deleted = HashSet::new();
    for effect in fx {
        match effect {
            Effect::SaveSlot(id) => {
                if !slots.contains(&id) {
                    slots.push(id);
                }
            }
            Effect::DeleteSlot(id) => {
                deleted.insert(id);
                writes.push(Write::DeleteSlot(id));
                if !slots.contains(&id) {
                    slots.push(id);
                }
            }
            Effect::SaveContainer(id) => {
                if !containers.contains(&id) {
                    containers.push(id);
                }
            }
            Effect::MoveContainer { container, to, .. } => {
                writes.push(Write::MoveContainer { container, to });
            }
            Effect::SaveImage(id) => {
                if let Some(image) = state.images.get(&id)
                    && let Ok(data) = serde_json::to_string(image)
                {
                    writes.push(Write::Image { id, data });
                }
            }
            Effect::Event(event) => writes.push(Write::Event(event)),
            Effect::Span { slot, status, at } => writes.push(Write::Span { slot, at, status }),
        }
    }
    let removed: HashMap<String, _> = state.removed.drain(..).map(|c| (c.id.clone(), c)).collect();
    for id in &containers {
        let Some(c) = state.containers.get(id).or_else(|| removed.get(id)) else {
            continue;
        };
        if let Ok(data) = serde_json::to_string(c) {
            writes.push(Write::Container {
                id: c.id.clone(),
                slot: c.slot,
                created: c.created,
                removed: c.removed,
                data,
            });
        }
    }
    for id in &slots {
        if deleted.contains(id) {
            continue;
        }
        if let Some(slot) = state.slots.get(id)
            && let Ok(data) = serde_json::to_string(slot)
        {
            writes.push(Write::Slot {
                id: *id,
                key: slot.key.clone(),
                data,
            });
        }
    }
    (writes, slots)
}

/// Follows Docker for as long as contmon runs, reconnecting with a backoff.
pub async fn run(shared: Arc<Shared>, docker: Docker) {
    let mut backoff = Duration::from_secs(1);
    loop {
        let started = now_ms();
        let error = match session(&shared, &docker).await {
            Ok(()) => "the event stream ended".to_owned(),
            Err(e) => e.to_string(),
        };
        let was_connected = shared.docker.read().is_ok_and(|d| d.connected);
        if was_connected {
            tracing::warn!(error = %error, "Lost Docker");
            shared.unknown_since(now_ms()).await;
        } else {
            tracing::warn!(error = %error, retry_in = ?backoff, "Can't reach Docker");
        }
        let previous = shared.docker.read().map_or_default(|d| d.clone());
        shared.set_docker(DockerStatus {
            connected: false,
            error: Some(error),
            since: if was_connected {
                now_ms()
            } else {
                previous.since
            },
            ..previous
        });
        let _ = shared.live.send(Live {
            slots: Vec::new(),
            events: Vec::new(),
        });
        // A session that lasted is a fresh start.
        if now_ms() - started > 60_000 {
            backoff = Duration::from_secs(1);
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(MAX_BACKOFF);
    }
}

/// One connection: events and the periodic work, until Docker fails.
async fn session(shared: &Shared, docker: &Docker) -> Result<(), docker::Error> {
    let info = docker.info().await?;
    let version = docker
        .version()
        .await
        .map(|v| v.version)
        .unwrap_or(info.server_version.clone());

    // Events first, so that nothing happens unseen between the sync and the stream.
    // The host's name, for notifications of what the first comparison finds.
    if let Ok(mut status) = shared.docker.write() {
        status.host.clone_from(&info.name);
    }
    let (tx, mut rx) = mpsc::channel::<DockerEvent>(4096);
    let stream_docker = docker.clone();
    let mut stream = tokio::spawn(async move { stream_docker.events(&tx).await });

    sync(shared, docker).await?;
    tracing::info!(host = %info.name, version = %version, "Following Docker");
    shared.set_docker(DockerStatus {
        connected: true,
        host: info.name.clone(),
        version,
        error: None,
        since: now_ms(),
    });
    let _ = shared.live.send(Live {
        slots: Vec::new(),
        events: Vec::new(),
    });

    let mut tick = tokio::time::interval(TICK);
    let mut last_sync = now_ms();
    let mut last_updates = 0;
    let mut last_heartbeat = 0;
    let mut last_prune = 0;
    loop {
        tokio::select! {
            event = rx.recv() => {
                let Some(event) = event else {
                    return match (&mut stream).await {
                        Ok(result) => result,
                        Err(_) => Ok(()),
                    };
                };
                if event.kind == "image" {
                    // Soon: a tag may name a newer image now.
                    last_updates = last_updates.min(now_ms() - UPDATES_EVERY + UPDATES_AFTER_PULL);
                    continue;
                }
                handle(shared, docker, event).await;
            }
            _ = tick.tick() => {
                let now = now_ms();
                shared.observe(Observation::Tick).await;
                if now - last_heartbeat >= HEARTBEAT_EVERY {
                    last_heartbeat = now;
                    if let Err(e) = shared.db.set_meta("heartbeat", &now.to_string()).await {
                        tracing::warn!(error = %e, "Saving the heartbeat failed");
                    }
                }
                if now - last_sync >= SYNC_EVERY {
                    last_sync = now;
                    sync(shared, docker).await?;
                }
                if now - last_updates >= UPDATES_EVERY {
                    last_updates = now;
                    check_updates(shared, docker).await;
                }
                if now - last_prune >= PRUNE_EVERY {
                    last_prune = now;
                    match shared.db.prune(now - shared.retention).await {
                        Ok(0) => {}
                        Ok(n) => tracing::info!(rows = n, "Pruned old history"),
                        Err(e) => tracing::warn!(error = %e, "Pruning failed"),
                    }
                }
            }
        }
    }
}

/// The image of a container, unless it is known already.
async fn image_of(shared: &Shared, docker: &Docker, inspect: &Inspect) -> Option<ImageInfo> {
    let known = shared
        .state
        .read()
        .is_ok_and(|s| s.images.contains_key(&inspect.image));
    if known || inspect.image.is_empty() {
        return None;
    }
    match docker.image(&inspect.image).await {
        Ok(image) => Some(ImageInfo::from_inspect(&image)),
        Err(docker::Error::NotFound) => None,
        Err(e) => {
            tracing::debug!(error = %e, image = %inspect.image, "Inspecting an image failed");
            None
        }
    }
}

async fn handle(shared: &Shared, docker: &Docker, event: DockerEvent) {
    tracing::debug!(action = %event.action, id = %event.actor.id, "Event");
    let inspect = if event.action == "destroy" {
        None
    } else {
        match docker.inspect(&event.actor.id).await {
            Ok(inspect) => Some(inspect),
            Err(docker::Error::NotFound) => None,
            Err(e) => {
                tracing::warn!(error = %e, id = %event.actor.id, "Inspecting a container failed");
                None
            }
        }
    };
    let image = match &inspect {
        Some(inspect) => image_of(shared, docker, inspect).await,
        None => None,
    };
    shared
        .observe(Observation::Event(event, Observed { inspect, image }))
        .await;
}

/// Compares every container with what is known.
async fn sync(shared: &Shared, docker: &Docker) -> Result<(), docker::Error> {
    let list = docker.containers().await?;
    let mut all = Vec::with_capacity(list.len());
    for summary in list {
        match docker.inspect(&summary.id).await {
            Ok(inspect) => {
                let image = image_of(shared, docker, &inspect).await;
                all.push((inspect, image));
            }
            // Removed meanwhile.
            Err(docker::Error::NotFound) => {}
            Err(e) => return Err(e),
        }
    }
    shared.observe(Observation::Sync(all)).await;
    Ok(())
}

/// Asks, for each tag the tracked containers follow, which image it names now.
async fn check_updates(shared: &Shared, docker: &Docker) {
    let wanted: Vec<(i64, String)> = {
        let Ok(state) = shared.state.read() else {
            return;
        };
        state
            .slots
            .values()
            .filter_map(|slot| {
                let current = slot.primary(&state.containers)?;
                let (_, _, digest) = split_ref(&current.image.reference);
                // Pinned by digest, or by id: nothing to follow.
                let by_id = current.image.reference.starts_with("sha256:");
                (digest.is_none() && !by_id && !current.image.reference.is_empty())
                    .then(|| (slot.id, current.image.reference.clone()))
            })
            .collect()
    };
    let mut cache: HashMap<String, Option<ImageInfo>> = HashMap::new();
    for (slot, reference) in wanted {
        let image = if let Some(image) = cache.get(&reference) {
            image.clone()
        } else {
            let image = docker
                .image(&reference)
                .await
                .ok()
                .map(|i| ImageInfo::from_inspect(&i));
            cache.insert(reference, image.clone());
            image
        };
        shared.observe(Observation::Newest { slot, image }).await;
    }
}
