//! The state of every tracked container, and what each thing Docker reports means for it.
//!
//! [`State::apply`] takes what was observed (an event with the container's inspect at the time, a full listing, or
//! the passing of time) and returns [`Effect`]s: what to save, the events it amounts to, the spans of the status
//! timeline. It does no I/O, so that sequences of observations can be tested as they are.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[cfg(test)]
use ts_rs::TS;

use crate::audit::{Audit, audit};
use crate::identity::{self, Role};
use crate::model::{DockerEvent, ImageDefaults, ImageInspect, Inspect, Snapshot};
use crate::time::parse_rfc3339;

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

/// Docker's stop timeout when the container sets none: after it, `docker stop` sends SIGKILL.
const DEFAULT_STOP_TIMEOUT: i64 = 10_000;
/// A die within the stop timeout plus this after a stopping signal was asked for (`docker stop`, a recreation,
/// `docker kill`), not a crash. Docker sends SIGKILL once the timeout is over, which renews it.
const STOP_MARGIN: i64 = MINUTE;
/// A finish Docker records this close to the time of a die event already handled is that die's.
const SAME_EXIT: i64 = 1000;
/// A tracked container left without a container this long is reported as removed: a replacement usually follows
/// within seconds.
const REMOVED_AFTER: i64 = MINUTE;
/// Restarts are counted over this long.
const RESTARTS_KEPT: i64 = DAY;
/// A container removed this soon after its creation was a throwaway (see [`Slot::ephemeral`]).
const THROWAWAY_WITHIN: i64 = 10 * MINUTE;
/// OOM kills of one container are reported once in this long; the others are counted into the next report.
const OOM_EVERY: i64 = HOUR;

#[derive(Debug, Clone)]
pub struct Settings {
    /// This many automatic restarts within `loop_window` are a restart loop.
    pub loop_restarts: usize,
    pub loop_window: i64,
    /// A restart loop is over once the container has gone this long without an automatic restart.
    pub loop_heal: i64,
    /// A container that is still starting (its health check hasn't passed yet) after this long is a problem.
    pub starting_grace: i64,
    /// Tracked containers without a container for this long are archived: no longer shown with the others.
    pub archive_after: i64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            loop_restarts: 3,
            loop_window: 10 * MINUTE,
            loop_heal: 10 * MINUTE,
            starting_grace: 5 * MINUTE,
            archive_after: 7 * DAY,
        }
    }
}

/// What a tracked container is doing, as the status timeline records it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "model.ts"))]
#[serde(rename_all = "camelCase")]
pub enum Status {
    /// Running, and healthy or without a health check.
    Running,
    /// Running, its health check not passed yet.
    Starting,
    Unhealthy,
    /// Exited, Docker restarts it.
    Restarting,
    /// Restarted again and again (see [`Settings::loop_restarts`]).
    Looping,
    /// Stopped on request, or a service that exited with 0.
    Stopped,
    /// Exited with an error, was killed for memory, or Docker gave up on it.
    Failed,
    /// A one-shot that exited with 0.
    Completed,
    Paused,
    /// Created, never started.
    Created,
    /// No container.
    Absent,
    /// Contmon wasn't watching, or couldn't reach Docker.
    Unknown,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Starting => "starting",
            Self::Unhealthy => "unhealthy",
            Self::Restarting => "restarting",
            Self::Looping => "looping",
            Self::Stopped => "stopped",
            Self::Failed => "failed",
            Self::Completed => "completed",
            Self::Paused => "paused",
            Self::Created => "created",
            Self::Absent => "absent",
            Self::Unknown => "unknown",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "running" => Self::Running,
            "starting" => Self::Starting,
            "unhealthy" => Self::Unhealthy,
            "restarting" => Self::Restarting,
            "looping" => Self::Looping,
            "stopped" => Self::Stopped,
            "failed" => Self::Failed,
            "completed" => Self::Completed,
            "paused" => Self::Paused,
            "created" => Self::Created,
            "absent" => Self::Absent,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "model.ts"))]
#[serde(rename_all = "camelCase")]
pub enum Severity {
    /// Something got better: healthy again, a loop ended, a one-shot completed.
    Good,
    Info,
    /// The configuration or the image changed.
    Change,
    Warning,
    Critical,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Good => "good",
            Self::Info => "info",
            Self::Change => "change",
            Self::Warning => "warning",
            Self::Critical => "critical",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "good" => Self::Good,
            "change" => Self::Change,
            "warning" => Self::Warning,
            "critical" => Self::Critical,
            _ => Self::Info,
        }
    }
}

/// What an image was, kept from when it was first seen: updaters remove the old image once the container runs the
/// new one.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageInfo {
    pub id: String,
    pub tags: Vec<String>,
    pub digests: Vec<String>,
    pub size: i64,
    pub created: Option<i64>,
    /// `org.opencontainers.image.version`, `.revision`, `.source`.
    pub version: Option<String>,
    pub revision: Option<String>,
    pub source: Option<String>,
    pub defaults: ImageDefaults,
}

impl ImageInfo {
    pub fn from_inspect(image: &ImageInspect) -> Self {
        let label = |key: &str| {
            image
                .config
                .labels
                .get(&format!("org.opencontainers.image.{key}"))
                .filter(|v| !v.is_empty())
                .cloned()
        };
        Self {
            id: image.id.clone(),
            tags: image.repo_tags.clone(),
            digests: image.repo_digests.clone(),
            size: image.size,
            created: parse_rfc3339(&image.created),
            version: label("version"),
            revision: label("revision"),
            source: label("source"),
            defaults: ImageDefaults::from(&image.config),
        }
    }
}

/// `repo[:tag][@digest]` split; the registry's port isn't a tag.
pub fn split_ref(reference: &str) -> (&str, Option<&str>, Option<&str>) {
    let (name, digest) = match reference.split_once('@') {
        Some((name, digest)) => (name, Some(digest)),
        None => (reference, None),
    };
    let last_slash = name.rfind('/').map_or(0, |i| i + 1);
    match name.rfind(':') {
        Some(colon) if colon >= last_slash => (
            name.get(..colon).unwrap_or(name),
            name.get(colon + 1..),
            digest,
        ),
        _ => (name, None, digest),
    }
}

/// Docker Hub's names without their implied parts, for comparing repositories.
fn normalize_repo(repo: &str) -> &str {
    repo.trim_start_matches("docker.io/")
        .trim_start_matches("index.docker.io/")
        .trim_start_matches("library/")
}

/// An image as a container used it, and how to get it back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "model.ts"))]
#[serde(rename_all = "camelCase")]
pub struct ImageRef {
    /// As the container named it: `name:tag`.
    pub reference: String,
    /// `sha256:...`
    pub id: String,
    /// The registry's digest of the image, `sha256:...`, when it came from a registry.
    pub digest: Option<String>,
    /// What brings exactly this image back: `repo@sha256:...`, or the id while the image is still on the host.
    pub pin: String,
    pub version: Option<String>,
    pub revision: Option<String>,
    pub created: Option<i64>,
    pub size: Option<i64>,
}

impl ImageRef {
    fn new(reference: &str, id: &str, image: Option<&ImageInfo>) -> Self {
        let (repo, _, pinned) = split_ref(reference);
        let digest = pinned.map(str::to_owned).or_else(|| {
            let digests = image.map_or_default(|i| i.digests.as_slice());
            let matching = digests.iter().find(|d| {
                d.split_once('@')
                    .is_some_and(|(r, _)| normalize_repo(r) == normalize_repo(repo))
            });
            matching
                .or_else(|| digests.first())
                .and_then(|d| d.split_once('@'))
                .map(|(_, digest)| digest.to_owned())
        });
        let pin = digest
            .as_ref()
            .map_or_else(|| id.to_owned(), |d| format!("{repo}@{d}"));
        Self {
            reference: reference.to_owned(),
            id: id.to_owned(),
            digest,
            pin,
            version: image.and_then(|i| i.version.clone()),
            revision: image.and_then(|i| i.revision.clone()),
            created: image.and_then(|i| i.created),
            size: image.map(|i| i.size),
        }
    }
}

/// A Docker container of a tracked container.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Instance {
    pub id: String,
    pub slot: i64,
    pub name: String,
    pub created: i64,
    pub removed: Option<i64>,
    pub image: ImageRef,
    pub restart_count: i64,
    /// Docker's: created, running, paused, restarting, removing, exited or dead.
    pub state: String,
    pub health: Option<String>,
    /// The last health check's output, while failing.
    pub health_output: Option<String>,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub exit_code: Option<i64>,
    pub oom_killed: bool,
    /// Its last exit was asked for (a stop, a kill).
    pub stopped: bool,
    pub ever_started: bool,
    pub snapshot: Snapshot,
    pub audit: Audit,
    pub role: Role,
    /// A kill sent to it: when and which signal, until it dies.
    #[serde(skip)]
    pub kill: Option<(i64, String)>,
    /// The finish of an exit a comparison with Docker found and reported, so that its die event, handled after
    /// the comparison, doesn't report it again.
    #[serde(default)]
    pub exit_reported: Option<i64>,
}

/// What a tracked container keeps of its last container, after that one is gone too.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Last {
    pub id: String,
    pub image: ImageRef,
    pub snapshot: Snapshot,
}

/// A container as one knows it: its name, through any number of Docker containers.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Slot {
    pub id: i64,
    pub key: String,
    pub name: String,
    pub project: Option<String>,
    pub service: Option<String>,
    pub role: Role,
    pub first_seen: i64,
    pub status: Status,
    pub status_since: i64,
    /// Its existing containers, oldest first.
    pub containers: Vec<String>,
    pub last: Option<Last>,
    /// Automatic restarts in the last day.
    pub restarts: VecDeque<i64>,
    pub loop_since: Option<i64>,
    /// Restarts since the loop began.
    pub loop_restarts: i64,
    pub last_exit: Option<i64>,
    pub last_oom: Option<i64>,
    /// The last OOM kill reported as an event, and those since, folded into the next one.
    #[serde(default)]
    pub oom_reported: Option<i64>,
    #[serde(default)]
    pub oom_unreported: i64,
    /// Since when it has no container.
    pub empty_since: Option<i64>,
    /// The removal was reported.
    pub removal_reported: bool,
    /// Its removal was acknowledged in the UI: it is archived at once, until it has a container again.
    #[serde(default)]
    pub dismissed: bool,
    /// A newer image of its tag is on the host, which it doesn't run yet.
    pub update_available: Option<ImageRef>,
    /// Containers it has had.
    pub instances: i64,
    /// Every container it had so far was a throwaway: run with `--rm`, or removed within minutes of its creation,
    /// and not part of a Compose project. Once it has none left it is archived at once, and its removal isn't news.
    /// Saved before it was known: not.
    #[serde(default)]
    pub ephemeral: bool,
    /// Its status before Contmon stopped knowing (Contmon stopped, or lost Docker), and since when: found again in
    /// the same status, with a container started before that, it has been in it all along.
    #[serde(default)]
    pub before_unknown: Option<(Status, i64)>,
    /// The start (its `status_since`) whose health check not passing within [`Settings::starting_grace`] was
    /// reported, so that it is reported once.
    #[serde(default)]
    pub starting_reported: Option<i64>,
    /// When its status timeline's latest row starts: a new row is never written at or before it.
    #[serde(default)]
    pub span_at: i64,
}

impl Slot {
    /// The container that says what this one is doing: a running one, else the newest.
    pub fn primary<'a>(&self, containers: &'a HashMap<String, Instance>) -> Option<&'a Instance> {
        let mut existing = self.containers.iter().filter_map(|id| containers.get(id));
        existing
            .clone()
            .rfind(|c| c.state == "running" || c.state == "restarting" || c.state == "paused")
            .or_else(|| existing.next_back())
    }

    pub fn archived(&self, now: i64, settings: &Settings) -> bool {
        self.empty_since.is_some_and(|since| {
            self.ephemeral || self.dismissed || now - since >= settings.archive_after
        })
    }
}

/// An event of a tracked container, as Contmon derives it from Docker's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewEvent {
    pub slot: i64,
    pub container: Option<String>,
    pub ts: i64,
    pub kind: Kind,
    pub severity: Severity,
    pub message: String,
    pub data: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "model.ts"))]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    /// First seen.
    Created,
    /// Replaced by a new container with the same image and configuration.
    Recreated,
    /// Replaced by a new container with another image.
    ImageUpdated,
    /// Replaced by a new container (or updated in place) with another configuration.
    ConfigChanged,
    Started,
    /// Restarted by Docker, by its restart policy.
    Restarted,
    Exited,
    Oom,
    Health,
    Paused,
    Unpaused,
    Renamed,
    /// No container left.
    Removed,
    LoopStarted,
    LoopEnded,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Recreated => "recreated",
            Self::ImageUpdated => "imageUpdated",
            Self::ConfigChanged => "configChanged",
            Self::Started => "started",
            Self::Restarted => "restarted",
            Self::Exited => "exited",
            Self::Oom => "oom",
            Self::Health => "health",
            Self::Paused => "paused",
            Self::Unpaused => "unpaused",
            Self::Renamed => "renamed",
            Self::Removed => "removed",
            Self::LoopStarted => "loopStarted",
            Self::LoopEnded => "loopEnded",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "created" => Self::Created,
            "recreated" => Self::Recreated,
            "imageUpdated" => Self::ImageUpdated,
            "configChanged" => Self::ConfigChanged,
            "started" => Self::Started,
            "restarted" => Self::Restarted,
            "exited" => Self::Exited,
            "oom" => Self::Oom,
            "health" => Self::Health,
            "paused" => Self::Paused,
            "unpaused" => Self::Unpaused,
            "renamed" => Self::Renamed,
            "removed" => Self::Removed,
            "loopStarted" => Self::LoopStarted,
            "loopEnded" => Self::LoopEnded,
            _ => return None,
        })
    }
}

/// What applying an observation asks of storage and the UI.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    SaveSlot(i64),
    /// The slot is gone, with its events: it only ever held a container on its way to another name.
    DeleteSlot(i64),
    SaveContainer(String),
    /// The container's events and spans belong to another slot now.
    MoveContainer {
        container: String,
        from: i64,
        to: i64,
    },
    SaveImage(String),
    Event(NewEvent),
    /// The slot's status from `at` on.
    Span {
        slot: i64,
        status: Status,
        at: i64,
    },
}

/// A container as observed: its inspect (`None` once it's gone) and its image's.
#[derive(Debug, Clone)]
pub struct Observed {
    pub inspect: Option<Inspect>,
    pub image: Option<ImageInfo>,
}

#[expect(clippy::large_enum_variant, reason = "made and taken one at a time")]
pub enum Observation {
    /// An event, with what was inspected right after it.
    Event(DockerEvent, Observed),
    /// Every container there is. Differences to what is known happened while nobody watched.
    Sync(Vec<(Inspect, Option<ImageInfo>)>),
    /// Time passes: loops heal, removals are reported.
    Tick,
    /// The image the tag of a tracked container names now.
    Newest { slot: i64, image: Option<ImageInfo> },
}

#[derive(Debug, Default)]
pub struct State {
    pub settings: Settings,
    pub slots: BTreeMap<i64, Slot>,
    pub by_key: HashMap<String, i64>,
    /// Existing containers.
    pub containers: HashMap<String, Instance>,
    pub images: HashMap<String, ImageInfo>,
    pub next_slot: i64,
    /// Compose services others wait to complete: one-shots.
    pub completions: HashSet<String>,
    /// Containers removed since storage last took them (see [`Effect::SaveContainer`]).
    pub removed: Vec<Instance>,
    /// When the observation being applied was made.
    pub observed_at: i64,
}

/// A container's health, while it runs: a stopped one keeps the last result of its check.
fn running_health(inspect: &Inspect) -> Option<String> {
    if !inspect.state.running {
        return None;
    }
    inspect
        .state
        .health
        .as_ref()
        .map(|h| h.status.clone())
        .filter(|h| !h.is_empty())
}

/// Sets a field of an event's data (an object).
fn set(data: &mut Value, key: &str, value: Value) {
    if let Some(object) = data.as_object_mut() {
        object.insert(key.to_owned(), value);
    }
}

fn health_output(inspect: &Inspect) -> Option<String> {
    let log = inspect.state.health.as_ref()?.log.last()?;
    let output = log.output.trim();
    if output.is_empty() {
        return Some(format!("exit code {}", log.exit_code));
    }
    Some(output.chars().take(1000).collect())
}

/// A signal's number, from `15`, `TERM` or `SIGTERM`.
fn signal_number(signal: &str) -> Option<i64> {
    let name = signal.trim().trim_start_matches("SIG");
    if let Ok(n) = name.parse() {
        return Some(n);
    }
    Some(match name.to_ascii_uppercase().as_str() {
        "HUP" => 1,
        "INT" => 2,
        "QUIT" => 3,
        "KILL" => 9,
        "USR1" => 10,
        "USR2" => 12,
        "TERM" => 15,
        "WINCH" => 28,
        "PWR" => 30,
        _ => return None,
    })
}

/// Whether a signal stops a container: the usual ones, or the one it is configured to stop with. Others (SIGHUP to
/// reload, SIGWINCH, SIGUSR1) don't, and a crash after them is a crash.
fn stops(signal: &str, stop_signal: &str) -> bool {
    let n = signal_number(signal);
    matches!(n, Some(2 | 3 | 9 | 15)) || (n.is_some() && n == signal_number(stop_signal))
}

fn signal_name(signal: &str) -> String {
    let name = match signal {
        "1" => "SIGHUP",
        "2" => "SIGINT",
        "3" => "SIGQUIT",
        "9" => "SIGKILL",
        "15" => "SIGTERM",
        other => return other.to_owned(),
    };
    name.to_owned()
}

pub fn duration(ms: i64) -> String {
    let s = ms / 1000;
    match s {
        ..60 => format!("{s}s"),
        60..3600 => format!("{}m {}s", s / 60, s % 60),
        3600..86_400 => format!("{}h {}m", s / 3600, (s % 3600) / 60),
        _ => format!("{}d {}h", s / 86_400, (s % 86_400) / 3600),
    }
}

impl State {
    pub fn new(settings: Settings) -> Self {
        Self {
            settings,
            next_slot: 1,
            ..Self::default()
        }
    }

    /// Adds a slot read from storage.
    pub fn restore_slot(&mut self, slot: Slot) {
        self.next_slot = self.next_slot.max(slot.id + 1);
        self.by_key.insert(slot.key.clone(), slot.id);
        self.slots.insert(slot.id, slot);
    }

    pub fn restore_container(&mut self, container: Instance) {
        self.containers.insert(container.id.clone(), container);
    }

    /// The removal of a tracked container without a container was acknowledged: it is archived now rather than
    /// after [`Settings::archive_after`]. `None` when there is no such tracked container, or it has a container.
    pub fn dismiss(&mut self, slot_id: i64) -> Option<Vec<Effect>> {
        let slot = self.slots.get_mut(&slot_id)?;
        slot.empty_since?;
        slot.dismissed = true;
        Some(vec![Effect::SaveSlot(slot_id)])
    }

    /// From `at` on nothing is known (Contmon stopped, or lost Docker): the next sync says what there is.
    pub fn unknown_since(&mut self, at: i64) -> Vec<Effect> {
        let mut fx = Vec::new();
        for slot in self.slots.values_mut() {
            if slot.status == Status::Unknown || slot.archived(at, &self.settings) {
                continue;
            }
            slot.before_unknown = Some((slot.status, slot.status_since));
            slot.status = Status::Unknown;
            slot.status_since = at;
            slot.span_at = at;
            fx.push(Effect::Span {
                slot: slot.id,
                status: Status::Unknown,
                at,
            });
            fx.push(Effect::SaveSlot(slot.id));
        }
        fx
    }

    pub fn apply(&mut self, observation: Observation, now: i64) -> Vec<Effect> {
        self.observed_at = now;
        let mut fx = Vec::new();
        match observation {
            Observation::Event(event, observed) => self.event(&event, &observed, &mut fx),
            Observation::Sync(all) => self.sync(all, now, &mut fx),
            Observation::Tick => self.tick(now, &mut fx),
            Observation::Newest { slot, image } => self.newest(slot, image, &mut fx),
        }
        fx
    }

    fn emit(
        fx: &mut Vec<Effect>,
        slot: i64,
        container: Option<&str>,
        ts: i64,
        kind: Kind,
        severity: Severity,
        message: impl Into<String>,
        data: Value,
    ) {
        fx.push(Effect::Event(NewEvent {
            slot,
            container: container.map(str::to_owned),
            ts,
            kind,
            severity,
            message: message.into(),
            data,
        }));
    }

    fn role_of(&self, inspect: &Inspect, key: &str) -> Role {
        let labels = &inspect.config.labels;
        let explicit = labels.contains_key(identity::ROLE_LABEL);
        // Others wait for it to complete, or it is removed once it exits (`--rm`): it runs to completion.
        if !explicit && (self.completions.contains(key) || inspect.host_config.auto_remove) {
            return Role::Oneshot;
        }
        identity::role(labels, &inspect.host_config.restart_policy.name)
    }

    fn slot_for(
        &mut self,
        key: &str,
        name: &str,
        project: Option<String>,
        service: Option<String>,
        role: Role,
        at: i64,
        fx: &mut Vec<Effect>,
    ) -> i64 {
        if let Some(&id) = self.by_key.get(key) {
            return id;
        }
        let id = self.next_slot;
        self.next_slot += 1;
        self.by_key.insert(key.to_owned(), id);
        self.slots.insert(
            id,
            Slot {
                id,
                key: key.to_owned(),
                name: name.to_owned(),
                project,
                service,
                role,
                first_seen: at,
                status: Status::Absent,
                status_since: at,
                containers: Vec::new(),
                last: None,
                restarts: VecDeque::new(),
                loop_since: None,
                loop_restarts: 0,
                last_exit: None,
                last_oom: None,
                oom_reported: None,
                oom_unreported: 0,
                empty_since: None,
                removal_reported: false,
                dismissed: false,
                update_available: None,
                instances: 0,
                ephemeral: true,
                before_unknown: None,
                starting_reported: None,
                span_at: 0,
            },
        );
        fx.push(Effect::SaveSlot(id));
        id
    }

    fn remember_image(&mut self, image: Option<ImageInfo>, fx: &mut Vec<Effect>) {
        if let Some(image) = image
            && !image.id.is_empty()
            && !self.images.contains_key(&image.id)
        {
            fx.push(Effect::SaveImage(image.id.clone()));
            self.images.insert(image.id.clone(), image);
        }
    }

    /// Learns of a container: a new one of a tracked container (a recreation, when it had one before) or of a new
    /// tracked container. Returns its slot, `None` when it isn't tracked.
    fn adopt(
        &mut self,
        inspect: &Inspect,
        image: Option<ImageInfo>,
        at: i64,
        missed: bool,
        fx: &mut Vec<Effect>,
    ) -> Option<i64> {
        if let Some(known) = self.containers.get(&inspect.id) {
            return Some(known.slot);
        }
        if identity::ignored(&inspect.config.labels) {
            return None;
        }
        self.remember_image(image, fx);
        let identity = identity::identify(&inspect.config.labels, inspect.name());
        if identity.project.is_some() {
            for dependency in identity::completed_dependencies(&inspect.config.labels) {
                if let Some(project) = &identity.project {
                    self.completions
                        .insert(format!("compose:{project}/{dependency}"));
                }
            }
        }
        let role = self.role_of(inspect, &identity.key);
        let slot_id = self.slot_for(
            &identity.key,
            inspect.name(),
            identity.project,
            identity.service,
            role,
            at,
            fx,
        );
        let image_info = self.images.get(&inspect.image);
        let snapshot = Snapshot::new(inspect, image_info.map(|i| &i.defaults));
        let image = ImageRef::new(&inspect.config.image, &inspect.image, image_info);
        let created = parse_rfc3339(&inspect.created).unwrap_or(at);
        let instance = Instance {
            id: inspect.id.clone(),
            slot: slot_id,
            name: inspect.name().to_owned(),
            created,
            removed: None,
            image: image.clone(),
            restart_count: inspect.restart_count,
            state: inspect.state.status.clone(),
            health: running_health(inspect),
            health_output: health_output(inspect),
            started_at: parse_rfc3339(&inspect.state.started_at),
            finished_at: parse_rfc3339(&inspect.state.finished_at),
            exit_code: parse_rfc3339(&inspect.state.finished_at).map(|_| inspect.state.exit_code),
            oom_killed: inspect.state.oom_killed,
            stopped: false,
            ever_started: parse_rfc3339(&inspect.state.started_at).is_some(),
            audit: audit(&snapshot, role),
            snapshot,
            role,
            kill: None,
            exit_reported: None,
        };
        let id = instance.id.clone();
        self.place(instance, slot_id, at, missed, fx);
        fx.push(Effect::SaveContainer(id));
        Some(slot_id)
    }

    /// Puts a container into a slot: the slot's newest, compared with the one before it.
    #[expect(
        clippy::too_many_lines,
        reason = "a first container, or what changed from the last one"
    )]
    fn place(
        &mut self,
        instance: Instance,
        slot_id: i64,
        at: i64,
        missed: bool,
        fx: &mut Vec<Effect>,
    ) {
        let Some(slot) = self.slots.get_mut(&slot_id) else {
            return;
        };
        let id = instance.id.clone();
        let mut data = json!({ "image": instance.image });
        if missed {
            set(&mut data, "missed", json!(true));
        }
        let previous = slot.last.take();
        slot.role = instance.role;
        slot.name = if identity::is_transient_name(&instance.name) {
            slot.name.clone()
        } else {
            instance.name.clone()
        };
        slot.instances += 1;
        slot.containers.push(id.clone());
        slot.empty_since = None;
        slot.removal_reported = false;
        slot.dismissed = false;
        if slot
            .update_available
            .as_ref()
            .is_some_and(|u| u.id == instance.image.id)
        {
            slot.update_available = None;
        }
        slot.last = Some(Last {
            id: id.clone(),
            image: instance.image.clone(),
            snapshot: instance.snapshot.clone(),
        });
        let ts = at;
        match previous {
            None => {
                Self::emit(
                    fx,
                    slot_id,
                    Some(&id),
                    ts,
                    Kind::Created,
                    Severity::Info,
                    "First seen",
                    data,
                );
            }
            Some(previous) => {
                // An image that isn't known is no update.
                let image_changed = previous.image.id != instance.image.id
                    && !previous.image.id.is_empty()
                    && !instance.image.id.is_empty();
                let changes = if previous.snapshot == Snapshot::default() {
                    Vec::new()
                } else {
                    instance.snapshot.diff(&previous.snapshot)
                };
                set(&mut data, "previous", json!(previous.id));
                if image_changed {
                    let mut d = data.clone();
                    set(&mut d, "old", json!(previous.image));
                    set(&mut d, "new", json!(instance.image));
                    let tag_changed = previous.image.reference != instance.image.reference;
                    let message = match (
                        tag_changed,
                        previous.image.version.as_deref(),
                        instance.image.version.as_deref(),
                    ) {
                        (true, _, _) => format!(
                            "Image changed: {} → {}",
                            previous.image.reference, instance.image.reference
                        ),
                        (false, Some(old), Some(new)) if old != new => {
                            format!("Image updated: {} {old} → {new}", instance.image.reference)
                        }
                        _ => format!("Image updated: {}", instance.image.reference),
                    };
                    Self::emit(
                        fx,
                        slot_id,
                        Some(&id),
                        ts,
                        Kind::ImageUpdated,
                        Severity::Change,
                        message,
                        d,
                    );
                }
                if !changes.is_empty() {
                    let mut d = data.clone();
                    let summary = changes
                        .iter()
                        .take(4)
                        .map(|c| c.path.as_str())
                        .collect::<Vec<_>>()
                        .join(", ");
                    let more = changes.len().saturating_sub(4);
                    let message = if more > 0 {
                        format!("Configuration changed: {summary} and {more} more")
                    } else {
                        format!("Configuration changed: {summary}")
                    };
                    set(&mut d, "changes", json!(changes));
                    Self::emit(
                        fx,
                        slot_id,
                        Some(&id),
                        ts,
                        Kind::ConfigChanged,
                        Severity::Change,
                        message,
                        d,
                    );
                }
                if !image_changed && changes.is_empty() {
                    Self::emit(
                        fx,
                        slot_id,
                        Some(&id),
                        ts,
                        Kind::Recreated,
                        Severity::Info,
                        "Recreated with the same image and configuration",
                        data,
                    );
                }
            }
        }
        self.containers.insert(id, instance);
        fx.push(Effect::SaveSlot(slot_id));
        self.refresh(slot_id, ts, fx);
    }

    /// Recomputes a slot's status; a new one starts a span.
    fn refresh(&mut self, slot_id: i64, at: i64, fx: &mut Vec<Effect>) {
        let Some(slot) = self.slots.get(&slot_id) else {
            return;
        };
        let status = match slot.primary(&self.containers) {
            None => Status::Absent,
            Some(_) if slot.loop_since.is_some() => Status::Looping,
            Some(c) => match c.state.as_str() {
                "running" => match c.health.as_deref() {
                    Some("starting") => Status::Starting,
                    Some("unhealthy") => Status::Unhealthy,
                    _ => Status::Running,
                },
                "restarting" => Status::Restarting,
                "paused" => Status::Paused,
                "created" => Status::Created,
                _ => {
                    let code = c.exit_code.unwrap_or(0);
                    // A kill not yet followed by its die (Docker may report the stop first) was asked for too.
                    let stopped = c.stopped || c.kill.is_some();
                    if c.oom_killed && !stopped {
                        Status::Failed
                    } else if c.role == Role::Oneshot {
                        if code == 0 {
                            Status::Completed
                        } else if stopped {
                            Status::Stopped
                        } else {
                            Status::Failed
                        }
                    } else if stopped || code == 0 {
                        Status::Stopped
                    } else {
                        Status::Failed
                    }
                }
            },
        };
        // Back from not knowing: in the status it was in, with the container it had then (started before Contmon
        // stopped knowing), it has been in it since before.
        let unknown_since = (slot.status == Status::Unknown).then_some(slot.status_since);
        // Removed before, it is still removed since then.
        let resumed = match (slot.before_unknown, unknown_since) {
            (Some((before, since)), Some(gap)) if before == status => (status == Status::Absent
                || slot
                    .primary(&self.containers)
                    .and_then(|c| c.started_at)
                    .is_some_and(|started| started <= gap))
            .then_some(since),
            _ => None,
        };
        let observed_at = self.observed_at;
        if let Some(slot) = self.slots.get_mut(&slot_id)
            && slot.status != status
        {
            // Docker's time of a change can be older than the timeline's latest row: a container created just
            // before Contmon stopped, found by its first comparison after the restart, is older than the time not
            // watched. Written at that time, the new row would sort before the "unknown" one, and the timeline would
            // keep saying unknown. Such a change is known from when it was observed. At the same time as the latest
            // row it replaces that row, as changes within a millisecond do, except the time not watched.
            let floor = if slot.status == Status::Unknown {
                slot.span_at + 1
            } else {
                slot.span_at
            };
            let at = if at >= floor {
                at
            } else {
                observed_at.max(floor)
            };
            slot.status = status;
            slot.status_since = resumed.unwrap_or(at);
            slot.before_unknown = None;
            slot.span_at = at;
            fx.push(Effect::Span {
                slot: slot_id,
                status,
                at,
            });
            fx.push(Effect::SaveSlot(slot_id));
        }
    }

    /// Counts an automatic restart; enough of them in a row start a loop.
    fn count_restart(
        &mut self,
        slot_id: i64,
        container: &str,
        at: i64,
        n: i64,
        missed: bool,
        fx: &mut Vec<Effect>,
    ) {
        let settings = self.settings.clone();
        let Some(slot) = self.slots.get_mut(&slot_id) else {
            return;
        };
        for _ in 0..n.clamp(0, 1000) {
            slot.restarts.push_back(at);
        }
        while slot
            .restarts
            .front()
            .is_some_and(|&t| at - t > RESTARTS_KEPT)
        {
            slot.restarts.pop_front();
        }
        let exit = slot
            .last_exit
            .map_or_default(|c| format!(" after exiting with code {c}"));
        if slot.loop_since.is_some() {
            slot.loop_restarts += n;
            fx.push(Effect::SaveSlot(slot_id));
            return;
        }
        let in_window: Vec<i64> = slot
            .restarts
            .iter()
            .copied()
            .filter(|&t| at - t <= settings.loop_window)
            .collect();
        let message = if n > 1 {
            format!("Restarted {n} times by Docker{exit}")
        } else {
            format!("Restarted by Docker{exit}")
        };
        let mut data =
            json!({ "count": n, "exitCode": slot.last_exit, "restartCount": slot.restarts.len() });
        if missed {
            set(&mut data, "missed", json!(true));
        }
        Self::emit(
            fx,
            slot_id,
            Some(container),
            at,
            Kind::Restarted,
            Severity::Warning,
            message,
            data,
        );
        if in_window.len() >= settings.loop_restarts {
            let since = in_window.first().copied().unwrap_or(at);
            slot.loop_since = Some(since);
            slot.loop_restarts = i64::try_from(in_window.len()).unwrap_or(i64::MAX);
            Self::emit(
                fx,
                slot_id,
                Some(container),
                at,
                Kind::LoopStarted,
                Severity::Critical,
                format!(
                    "Restart loop: {} restarts in {}",
                    in_window.len(),
                    duration(at - since)
                ),
                json!({ "restarts": in_window.len(), "since": since, "exitCode": slot.last_exit }),
            );
        }
        fx.push(Effect::SaveSlot(slot_id));
    }

    /// Updates what is known of a container from a fresh inspect.
    fn update(&mut self, inspect: &Inspect, fx: &mut Vec<Effect>) {
        let Some(c) = self.containers.get_mut(&inspect.id) else {
            return;
        };
        c.state.clone_from(&inspect.state.status);
        c.health = running_health(inspect);
        c.health_output = health_output(inspect);
        let started = parse_rfc3339(&inspect.state.started_at);
        // Docker doesn't always flag an OOM kill it reported as an event: what is known of the current run stays, a
        // new run starts over.
        c.oom_killed = if started.is_some() && started != c.started_at {
            inspect.state.oom_killed
        } else {
            c.oom_killed || inspect.state.oom_killed
        };
        if let Some(started) = started {
            c.started_at = Some(started);
            c.ever_started = true;
        }
        if let Some(finished) = parse_rfc3339(&inspect.state.finished_at) {
            c.finished_at = Some(finished);
            c.exit_code = Some(inspect.state.exit_code);
        }
        let name = inspect.name();
        if !name.is_empty() {
            name.clone_into(&mut c.name);
        }
        fx.push(Effect::SaveContainer(inspect.id.clone()));
    }

    #[expect(clippy::too_many_lines, reason = "one Docker action after another")]
    fn event(&mut self, event: &DockerEvent, observed: &Observed, fx: &mut Vec<Effect>) {
        if event.kind != "container" {
            return;
        }
        let ts = event.time_nano / 1_000_000;
        let id = event.actor.id.as_str();
        let action = event.action.as_str();
        let attributes = &event.actor.attributes;

        // A container this missed the creation of (before the first sync, or its events were lost): adopted now.
        if !self.containers.contains_key(id) {
            if action == "destroy" {
                return;
            }
            let Some(inspect) = &observed.inspect else {
                return;
            };
            if self
                .adopt(inspect, observed.image.clone(), ts, false, fx)
                .is_none()
            {
                return;
            }
            if action == "create" {
                return;
            }
        }
        let Some(slot_id) = self.containers.get(id).map(|c| c.slot) else {
            return;
        };
        let role = self.slots.get(&slot_id).map_or(Role::Service, |s| s.role);
        let looping = self
            .slots
            .get(&slot_id)
            .is_some_and(|s| s.loop_since.is_some());

        match action.split(':').next().unwrap_or("").trim() {
            "kill" => {
                if let Some(c) = self.containers.get_mut(id) {
                    let signal = attributes.get("signal").cloned().unwrap_or_default();
                    if stops(&signal, &c.snapshot.stop_signal) {
                        c.kill = Some((ts, signal));
                    }
                }
            }
            // Only a stop asked for through the API (`docker stop`, Compose, an updater) is reported.
            "stop" => {
                if let Some(inspect) = &observed.inspect {
                    self.update(inspect, fx);
                }
                if let Some(c) = self.containers.get_mut(id)
                    && c.state != "running"
                {
                    c.stopped = true;
                }
            }
            "start" => {
                let old_count = self.containers.get(id).map_or(0, |c| c.restart_count);
                let new_count = observed
                    .inspect
                    .as_ref()
                    .map_or(old_count, |i| i.restart_count);
                if let Some(inspect) = &observed.inspect {
                    self.update(inspect, fx);
                }
                if let Some(c) = self.containers.get_mut(id) {
                    c.restart_count = new_count;
                    c.kill = None;
                    c.stopped = false;
                    c.ever_started = true;
                    // The start this event is about, even when the inspect saw a later state.
                    if c.state != "running" && c.state != "restarting" && observed.inspect.is_none()
                    {
                        c.state = "running".into();
                    }
                }
                if new_count > old_count {
                    self.count_restart(slot_id, id, ts, new_count - old_count, false, fx);
                } else if !looping {
                    let message = if role == Role::Oneshot {
                        "Run started"
                    } else {
                        "Started"
                    };
                    Self::emit(
                        fx,
                        slot_id,
                        Some(id),
                        ts,
                        Kind::Started,
                        Severity::Info,
                        message,
                        Value::Null,
                    );
                }
            }
            "die" => {
                let code = attributes
                    .get("exitCode")
                    .and_then(|c| c.parse::<i64>().ok())
                    .or_else(|| observed.inspect.as_ref().map(|i| i.state.exit_code))
                    .unwrap_or(0);
                // A comparison with Docker, between this die and its handling, may have reported this exit.
                let reported = observed
                    .inspect
                    .as_ref()
                    .and_then(|i| parse_rfc3339(&i.state.finished_at))
                    .is_some_and(|f| {
                        self.containers
                            .get(id)
                            .is_some_and(|c| c.exit_reported == Some(f))
                    });
                if let Some(inspect) = &observed.inspect {
                    self.update(inspect, fx);
                }
                let newer = self
                    .slots
                    .get(&slot_id)
                    .is_some_and(|s| s.containers.last().is_some_and(|last| last != id));
                let Some(c) = self.containers.get_mut(id) else {
                    return;
                };
                let timeout = c
                    .snapshot
                    .stop_timeout
                    .filter(|t| *t >= 0)
                    .map_or(DEFAULT_STOP_TIMEOUT, |t| t * 1000);
                let kill = c
                    .kill
                    .take()
                    .filter(|(at, _)| ts - at <= timeout + STOP_MARGIN);
                let oom = c.oom_killed;
                let memory = c.snapshot.memory;
                // Asked for: a stopping signal shortly before, or the stop Docker reported before this die.
                let stopped_first = c.stopped;
                c.stopped = kill.is_some() || stopped_first;
                c.exit_code = Some(code);
                c.finished_at = Some(ts);
                if observed.inspect.is_none()
                    || c.state == "running" && c.started_at.is_some_and(|s| s <= ts)
                {
                    c.state = "exited".into();
                }
                let ran = c.started_at.map(|s| ts - s).filter(|d| *d >= 0);
                let ran_text = ran.map_or_default(|d| format!(" after {}", duration(d)));
                let mut data = json!({ "exitCode": code, "oom": oom, "ran": ran });
                let (severity, message) = if kill.is_none() && stopped_first {
                    let why = if newer {
                        "Stopped for its replacement"
                    } else {
                        "Stopped"
                    };
                    (Severity::Info, format!("{why}, exit code {code}"))
                } else if let Some((_, signal)) = &kill {
                    set(&mut data, "signal", json!(signal));
                    let why = if newer {
                        "Stopped for its replacement"
                    } else {
                        "Stopped"
                    };
                    (
                        Severity::Info,
                        format!("{why} ({}), exit code {code}", signal_name(signal)),
                    )
                } else if oom {
                    (
                        Severity::Critical,
                        format!("Killed: out of memory{ran_text}"),
                    )
                } else if code == 137 {
                    // A SIGKILL nobody asked for: the kernel's OOM killer, most likely, which Docker doesn't always
                    // notice when the container exits right after it.
                    let why = if memory > 0 {
                        ", likely out of memory"
                    } else {
                        ""
                    };
                    (
                        Severity::Critical,
                        format!("Killed (SIGKILL){why}{ran_text}"),
                    )
                } else if code == 0 {
                    if role == Role::Oneshot {
                        (Severity::Good, format!("Completed{ran_text}"))
                    } else {
                        (Severity::Warning, format!("Exited with code 0{ran_text}"))
                    }
                } else if role == Role::Oneshot {
                    (
                        Severity::Critical,
                        format!("Failed with code {code}{ran_text}"),
                    )
                } else {
                    (
                        Severity::Critical,
                        format!("Crashed with code {code}{ran_text}"),
                    )
                };
                if let Some(slot) = self.slots.get_mut(&slot_id) {
                    slot.last_exit = Some(code);
                }
                if !looping && !reported {
                    Self::emit(
                        fx,
                        slot_id,
                        Some(id),
                        ts,
                        Kind::Exited,
                        severity,
                        message,
                        data,
                    );
                }
            }
            "oom" => {
                if let Some(c) = self.containers.get_mut(id) {
                    c.oom_killed = true;
                }
                let memory = self.containers.get(id).map_or(0, |c| c.snapshot.memory);
                // A container whose processes are killed again and again (a browser's, say) gets an event an hour,
                // with how many more there were.
                let mut folded = None;
                if let Some(slot) = self.slots.get_mut(&slot_id) {
                    slot.last_oom = Some(ts);
                    if looping || slot.oom_reported.is_some_and(|at| ts - at < OOM_EVERY) {
                        slot.oom_unreported += 1;
                    } else {
                        folded = Some(std::mem::take(&mut slot.oom_unreported));
                        slot.oom_reported = Some(ts);
                    }
                }
                if let Some(more) = folded {
                    let limit = if memory > 0 {
                        format!(" (limit {} MiB)", memory / 1024 / 1024)
                    } else {
                        String::new()
                    };
                    let more_text = match more {
                        0 => String::new(),
                        1 => ", and 1 more before".to_owned(),
                        n => format!(", and {n} more before"),
                    };
                    Self::emit(
                        fx,
                        slot_id,
                        Some(id),
                        ts,
                        Kind::Oom,
                        Severity::Critical,
                        format!("Out of memory{limit}: a process was killed{more_text}"),
                        json!({ "memory": memory, "more": more }),
                    );
                }
                fx.push(Effect::SaveSlot(slot_id));
            }
            "health_status" => {
                let status = action
                    .split_once(':')
                    .map_or("", |(_, s)| s.trim())
                    .to_owned();
                let previous = self.containers.get(id).and_then(|c| c.health.clone());
                if let Some(inspect) = &observed.inspect {
                    self.update(inspect, fx);
                }
                let since = self.slots.get(&slot_id).map(|s| s.status_since);
                if let Some(c) = self.containers.get_mut(id) {
                    c.health = Some(status.clone());
                }
                if previous.as_deref() == Some(status.as_str()) {
                    return self.refresh(slot_id, ts, fx);
                }
                let output = self
                    .containers
                    .get(id)
                    .and_then(|c| c.health_output.clone());
                match status.as_str() {
                    "healthy" => {
                        let message = if previous.as_deref() == Some("unhealthy") {
                            let after =
                                since.map_or_default(|s| format!(" after {}", duration(ts - s)));
                            format!("Healthy again{after}")
                        } else {
                            "Healthy".into()
                        };
                        let severity = if previous.as_deref() == Some("unhealthy") {
                            Severity::Good
                        } else {
                            Severity::Info
                        };
                        Self::emit(
                            fx,
                            slot_id,
                            Some(id),
                            ts,
                            Kind::Health,
                            severity,
                            message,
                            json!({ "status": status }),
                        );
                    }
                    "unhealthy" => {
                        let text = output
                            .clone()
                            .map_or_default(|o| format!(": {}", o.lines().next().unwrap_or("")));
                        Self::emit(
                            fx,
                            slot_id,
                            Some(id),
                            ts,
                            Kind::Health,
                            Severity::Critical,
                            format!("Unhealthy{text}"),
                            json!({ "status": status, "output": output }),
                        );
                    }
                    _ => {}
                }
            }
            "pause" => {
                if let Some(c) = self.containers.get_mut(id) {
                    c.state = "paused".into();
                }
                Self::emit(
                    fx,
                    slot_id,
                    Some(id),
                    ts,
                    Kind::Paused,
                    Severity::Warning,
                    "Paused",
                    Value::Null,
                );
            }
            "unpause" => {
                if let Some(c) = self.containers.get_mut(id) {
                    c.state = "running".into();
                }
                Self::emit(
                    fx,
                    slot_id,
                    Some(id),
                    ts,
                    Kind::Unpaused,
                    Severity::Info,
                    "Unpaused",
                    Value::Null,
                );
            }
            "rename" => self.rename(id, slot_id, attributes, observed, ts, fx),
            "update" => {
                if let Some(inspect) = &observed.inspect {
                    self.update(inspect, fx);
                    let image = self.images.get(&inspect.image).map(|i| i.defaults.clone());
                    let snapshot = Snapshot::new(inspect, image.as_ref());
                    if let Some(c) = self.containers.get_mut(id) {
                        let changes = snapshot.diff(&c.snapshot);
                        c.audit = audit(&snapshot, c.role);
                        c.snapshot = snapshot.clone();
                        if !changes.is_empty() {
                            let summary = changes
                                .iter()
                                .map(|c| c.path.as_str())
                                .collect::<Vec<_>>()
                                .join(", ");
                            Self::emit(
                                fx,
                                slot_id,
                                Some(id),
                                ts,
                                Kind::ConfigChanged,
                                Severity::Change,
                                format!("Updated in place: {summary}"),
                                json!({ "changes": changes }),
                            );
                        }
                    }
                    if let Some(slot) = self.slots.get_mut(&slot_id)
                        && let Some(last) = &mut slot.last
                        && last.id == id
                    {
                        last.snapshot = snapshot;
                    }
                    fx.push(Effect::SaveSlot(slot_id));
                }
            }
            "destroy" => self.remove(id, ts, fx),
            _ => {
                if let Some(inspect) = &observed.inspect {
                    self.update(inspect, fx);
                }
            }
        }
        if self.containers.contains_key(id) {
            fx.push(Effect::SaveContainer(id.to_owned()));
        }
        self.refresh(slot_id, ts, fx);
    }

    fn rename(
        &mut self,
        id: &str,
        slot_id: i64,
        attributes: &BTreeMap<String, String>,
        observed: &Observed,
        ts: i64,
        fx: &mut Vec<Effect>,
    ) {
        let new_name = attributes
            .get("name")
            .map(|n| n.trim_start_matches('/').to_owned())
            .or_else(|| observed.inspect.as_ref().map(|i| i.name().to_owned()))
            .unwrap_or_default();
        let old_name = attributes
            .get("oldName")
            .map_or_default(|n| n.trim_start_matches('/').to_owned());
        let Some(c) = self.containers.get_mut(id) else {
            return;
        };
        c.name.clone_from(&new_name);
        let ever_started = c.ever_started;
        let labels = observed
            .inspect
            .as_ref()
            .map_or_default(|i| i.config.labels.clone());
        let identity = identity::identify(&labels, &new_name);
        let current_key = self.slots.get(&slot_id).map_or_default(|s| s.key.clone());

        if identity.key != current_key && identity.project.is_none() {
            // A container known by its name, under another name now: it belongs with that name. What its old name
            // held only for it (a random name it was created under) goes.
            let Some(mut instance) = self.containers.remove(id) else {
                return;
            };
            if let Some(slot) = self.slots.get_mut(&slot_id) {
                slot.containers.retain(|c| c != id);
                slot.instances -= 1;
                if slot.last.as_ref().is_some_and(|l| l.id == id) {
                    slot.last = None;
                }
            }
            let only_this = self
                .slots
                .get(&slot_id)
                .is_some_and(|s| s.instances <= 0 && s.containers.is_empty());
            let target = self.slot_for(&identity.key, &new_name, None, None, instance.role, ts, fx);
            instance.slot = target;
            // Its events under a name it only had on the way to this one go with that name.
            if !only_this {
                fx.push(Effect::MoveContainer {
                    container: id.to_owned(),
                    from: slot_id,
                    to: target,
                });
            }
            if only_this {
                if let Some(slot) = self.slots.remove(&slot_id) {
                    self.by_key.remove(&slot.key);
                }
                fx.push(Effect::DeleteSlot(slot_id));
            } else {
                if let Some(slot) = self.slots.get_mut(&slot_id) {
                    slot.empty_since = slot.containers.is_empty().then_some(ts);
                }
                self.refresh(slot_id, ts, fx);
            }
            self.place(instance, target, ts, false, fx);
            fx.push(Effect::SaveContainer(id.to_owned()));
            return;
        }
        if let Some(slot) = self.slots.get_mut(&slot_id)
            && slot.containers.last().is_some_and(|l| l == id)
        {
            slot.name.clone_from(&new_name);
            fx.push(Effect::SaveSlot(slot_id));
        }
        // Renames on the way to a recreation (from a temporary name, before the first start) aren't news.
        if ever_started && !identity::is_transient_name(&old_name) && !old_name.is_empty() {
            Self::emit(
                fx,
                slot_id,
                Some(id),
                ts,
                Kind::Renamed,
                Severity::Info,
                format!("Renamed: {old_name} → {new_name}"),
                json!({ "old": old_name, "new": new_name }),
            );
        }
    }

    fn remove(&mut self, id: &str, ts: i64, fx: &mut Vec<Effect>) {
        let Some(mut c) = self.containers.remove(id) else {
            return;
        };
        c.removed = Some(ts);
        c.state = "removed".into();
        let slot_id = c.slot;
        let throwaway = c.snapshot.auto_remove || ts - c.created < THROWAWAY_WITHIN;
        fx.push(Effect::SaveContainer(id.to_owned()));
        // Saved from what's in `removed`.
        self.removed.push(c);
        if let Some(slot) = self.slots.get_mut(&slot_id) {
            slot.ephemeral &= throwaway && slot.project.is_none();
            slot.containers.retain(|x| x != id);
            if slot.containers.is_empty() {
                slot.empty_since = Some(ts);
                slot.removal_reported = false;
            }
            fx.push(Effect::SaveSlot(slot_id));
        }
        self.refresh(slot_id, ts, fx);
    }

    fn tick(&mut self, now: i64, fx: &mut Vec<Effect>) {
        let settings = self.settings.clone();
        let ids: Vec<i64> = self.slots.keys().copied().collect();
        for slot_id in ids {
            let primary = self
                .slots
                .get(&slot_id)
                .and_then(|s| s.primary(&self.containers));
            let running = primary.is_some_and(|c| c.state == "running");
            let primary = primary.map(|c| c.id.clone());
            let Some(slot) = self.slots.get_mut(&slot_id) else {
                continue;
            };
            let before = slot.restarts.len();
            while slot
                .restarts
                .front()
                .is_some_and(|&t| now - t > RESTARTS_KEPT)
            {
                slot.restarts.pop_front();
            }
            let mut changed = before != slot.restarts.len();
            if let Some(since) = slot.loop_since {
                let last = slot.restarts.back().copied().unwrap_or(since);
                if now - last >= settings.loop_heal {
                    let restarts = slot.loop_restarts;
                    slot.loop_since = None;
                    slot.loop_restarts = 0;
                    changed = true;
                    let (severity, message) = if running {
                        (
                            Severity::Good,
                            format!(
                                "Restart loop over: {restarts} restarts in {}, running for {}",
                                duration(last - since),
                                duration(now - last)
                            ),
                        )
                    } else {
                        (
                            Severity::Warning,
                            format!(
                                "Restart loop over: {restarts} restarts in {}, no longer restarted",
                                duration(last - since)
                            ),
                        )
                    };
                    Self::emit(
                        fx,
                        slot_id,
                        None,
                        now,
                        Kind::LoopEnded,
                        severity,
                        message,
                        json!({ "restarts": restarts, "since": since, "last": last }),
                    );
                }
            }
            changed |= Self::starting_too_long(slot, primary.as_deref(), now, &settings, fx);
            if let Some(since) = slot.empty_since
                && !slot.removal_reported
                && now - since >= REMOVED_AFTER
            {
                slot.removal_reported = true;
                changed = true;
                let severity = if slot.role == Role::Oneshot || slot.ephemeral || slot.dismissed {
                    Severity::Info
                } else {
                    Severity::Warning
                };
                Self::emit(
                    fx,
                    slot_id,
                    None,
                    since,
                    Kind::Removed,
                    severity,
                    "Removed: no container left",
                    Value::Null,
                );
            }
            if changed {
                fx.push(Effect::SaveSlot(slot_id));
                self.refresh(slot_id, now, fx);
            }
        }
    }

    /// A start whose health check hasn't passed for longer than it should take: reported once per start.
    fn starting_too_long(
        slot: &mut Slot,
        container: Option<&str>,
        now: i64,
        settings: &Settings,
        fx: &mut Vec<Effect>,
    ) -> bool {
        let since = slot.status_since;
        if slot.status != Status::Starting
            || now - since <= settings.starting_grace
            || slot.starting_reported == Some(since)
        {
            return false;
        }
        slot.starting_reported = Some(since);
        Self::emit(
            fx,
            slot.id,
            container,
            now,
            Kind::Health,
            Severity::Warning,
            format!("Health check not passed after {}", duration(now - since)),
            json!({ "status": "starting", "since": since }),
        );
        true
    }

    fn newest(&mut self, slot_id: i64, image: Option<ImageInfo>, fx: &mut Vec<Effect>) {
        let Some(image) = image else {
            return;
        };
        let Some(slot) = self.slots.get(&slot_id) else {
            return;
        };
        let Some(current) = slot.primary(&self.containers) else {
            return;
        };
        let reference = current.image.reference.clone();
        let available = (image.id != current.image.id)
            .then(|| ImageRef::new(&reference, &image.id, Some(&image)));
        self.remember_image(Some(image), fx);
        if let Some(slot) = self.slots.get_mut(&slot_id)
            && slot.update_available != available
        {
            slot.update_available = available;
            fx.push(Effect::SaveSlot(slot_id));
        }
    }

    /// Compares every container there is with what is known: what differs happened unobserved.
    #[expect(
        clippy::too_many_lines,
        reason = "one kind of difference after another"
    )]
    fn sync(&mut self, all: Vec<(Inspect, Option<ImageInfo>)>, now: i64, fx: &mut Vec<Effect>) {
        let present: HashSet<String> = all.iter().map(|(i, _)| i.id.clone()).collect();
        // Creation order, so that a recreation is compared with what it replaced.
        let mut all = all;
        all.sort_by_key(|(i, _)| parse_rfc3339(&i.created).unwrap_or(0));
        for (inspect, image) in all {
            let Some(known) = self.containers.get(&inspect.id).cloned() else {
                let created = parse_rfc3339(&inspect.created).unwrap_or(now);
                self.adopt(&inspect, image, created, true, fx);
                continue;
            };
            let slot_id = known.slot;
            let looping = self
                .slots
                .get(&slot_id)
                .is_some_and(|s| s.loop_since.is_some());
            self.update(&inspect, fx);
            let started = parse_rfc3339(&inspect.state.started_at);
            let finished = parse_rfc3339(&inspect.state.finished_at);
            let missed = json!({ "missed": true });
            if inspect.restart_count > known.restart_count {
                if let Some(c) = self.containers.get_mut(&inspect.id) {
                    c.restart_count = inspect.restart_count;
                }
                self.count_restart(
                    slot_id,
                    &inspect.id,
                    started.unwrap_or(now),
                    inspect.restart_count - known.restart_count,
                    true,
                    fx,
                );
            } else if started.is_some()
                && started != known.started_at
                && inspect.state.running
                && !looping
            {
                Self::emit(
                    fx,
                    slot_id,
                    Some(&inspect.id),
                    started.unwrap_or(now),
                    Kind::Started,
                    Severity::Info,
                    "Started",
                    missed.clone(),
                );
            }
            // The exit known already, from its die event: that one has the event's time, a little apart from the
            // finish Docker records.
            let known_exit = finished
                .zip(known.finished_at)
                .is_some_and(|(f, k)| (f - k).abs() < SAME_EXIT);
            if finished.is_some() && !known_exit && !inspect.state.running && !looping {
                if let Some(c) = self.containers.get_mut(&inspect.id) {
                    c.exit_reported = finished;
                }
                let code = inspect.state.exit_code;
                let (severity, message) = if inspect.state.oom_killed {
                    (Severity::Critical, "Killed: out of memory".to_owned())
                } else if code == 0 {
                    if known.role == Role::Oneshot {
                        (Severity::Good, "Completed".to_owned())
                    } else {
                        (Severity::Warning, "Exited with code 0".to_owned())
                    }
                } else {
                    (Severity::Critical, format!("Exited with code {code}"))
                };
                let mut data =
                    json!({ "exitCode": code, "oom": inspect.state.oom_killed, "missed": true });
                // Stopped, most likely, by SIGTERM (143) or SIGINT (130) or SIGKILL after a stop timeout (137).
                if matches!(code, 130 | 137 | 143) && !inspect.state.oom_killed {
                    if let Some(c) = self.containers.get_mut(&inspect.id) {
                        c.stopped = true;
                    }
                    set(&mut data, "signal", json!(code - 128));
                    Self::emit(
                        fx,
                        slot_id,
                        Some(&inspect.id),
                        finished.unwrap_or(now),
                        Kind::Exited,
                        Severity::Info,
                        format!("Stopped, exit code {code}"),
                        data,
                    );
                } else {
                    Self::emit(
                        fx,
                        slot_id,
                        Some(&inspect.id),
                        finished.unwrap_or(now),
                        Kind::Exited,
                        severity,
                        message,
                        data,
                    );
                }
                if let Some(slot) = self.slots.get_mut(&slot_id) {
                    slot.last_exit = Some(code);
                }
            }
            let health = running_health(&inspect);
            if health != known.health && !looping {
                match health.as_deref() {
                    Some("unhealthy") => {
                        let output = health_output(&inspect);
                        Self::emit(
                            fx,
                            slot_id,
                            Some(&inspect.id),
                            now,
                            Kind::Health,
                            Severity::Critical,
                            "Unhealthy",
                            json!({ "status": "unhealthy", "output": output, "missed": true }),
                        );
                    }
                    Some("healthy") if known.health.as_deref() == Some("unhealthy") => {
                        Self::emit(
                            fx,
                            slot_id,
                            Some(&inspect.id),
                            now,
                            Kind::Health,
                            Severity::Good,
                            "Healthy again",
                            json!({ "status": "healthy", "missed": true }),
                        );
                    }
                    _ => {}
                }
            }
            self.refresh(slot_id, now, fx);
        }
        let gone: Vec<String> = self
            .containers
            .keys()
            .filter(|id| !present.contains(*id))
            .cloned()
            .collect();
        for id in gone {
            self.remove(&id, now, fx);
        }
        // Those without containers too, after nothing was known of them for a while.
        let ids: Vec<i64> = self.slots.keys().copied().collect();
        for id in ids {
            self.refresh(id, now, fx);
        }
    }
}

#[cfg(test)]
mod tests;
