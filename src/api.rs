//! Types of the UI's WebSocket RPC protocol, shared with the frontend.
//!
//! `cargo test` exports them as TypeScript into `web/src/api/generated/` (see `mise run bindings`).
//!
//! # Protocol
//!
//! The client sends text frames that are either a single [`Request`] or a JSON array of them. Every request carries
//! a client-chosen `id`, and the requests of one frame run concurrently: each gets its own response, a
//! [`ServerMessage::Result`] or [`ServerMessage::Error`] with the same `id`, as soon as it completes.
//!
//! A `*.subscribe` call answers with a `null` result and then pushes [`ServerMessage::Event`]s tagged with the
//! subscribing request's `id` until the client sends `unsubscribe` with that id, or disconnects.
//!
//! A client that offers the `contmon.deflate` subprotocol gets messages of [`DEFLATE_MIN`] bytes and more as binary
//! frames, compressed with zlib (RFC 1950), which browsers inflate natively (`DecompressionStream("deflate")`).
//!
//! Nothing changes anything on the Docker host. Only `container.archive` changes something at all: what Contmon
//! shows. Times are unix milliseconds.

use serde::{Deserialize, Serialize};

#[cfg(test)]
use ts_rs::TS;

use crate::audit::Audit;
use crate::identity::Role;
use crate::model::Snapshot;
use crate::state::{ImageRef, Severity, Status};

pub const DEFLATE_PROTOCOL: &str = "contmon.deflate";
pub const DEFLATE_MIN: usize = 1024;

#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "rpc.ts"))]
pub struct Request {
    pub id: String,
    #[serde(flatten)]
    pub call: Call,
}

/// Every method, with its parameters.
#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "rpc.ts"))]
#[serde(tag = "method", content = "params")]
pub enum Call {
    /// Result: [`Meta`].
    #[serde(rename = "meta.get")]
    MetaGet,
    /// Result: `ContainerRow[]`, every tracked container (archived ones too, marked).
    #[serde(rename = "containers.list")]
    ContainersList,
    /// Result: [`ContainerDetail`].
    #[serde(rename = "container.get")]
    ContainerGet(IdParams),
    /// Result: `null`. Archives a tracked container that has no container left (its removal was intended) now,
    /// rather than once it has been gone for `archive_after`. It is shown again once it has a container again.
    /// `badRequest` while it has a container.
    #[serde(rename = "container.archive")]
    ContainerArchive(IdParams),
    /// Result: [`EventPage`], newest first.
    #[serde(rename = "events.list")]
    EventsList(EventsParams),
    /// Result: [`Timeline`]: the status of every tracked container over a period, in buckets.
    #[serde(rename = "timeline.get")]
    TimelineGet(TimelineParams),
    /// Result: `null`, then [`LiveEvent`]s: what changed, as it changes.
    #[serde(rename = "live.subscribe")]
    LiveSubscribe,
    /// Result: `null`. Ends the subscription started by the request with this id.
    #[serde(rename = "unsubscribe")]
    Unsubscribe(UnsubscribeParams),
}

#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "rpc.ts"))]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ServerMessage {
    Result {
        id: String,
        #[cfg_attr(test, ts(type = "unknown"))]
        result: serde_json::Value,
    },
    Error {
        /// `null` when the frame couldn't be parsed far enough to know the request's id.
        id: Option<String>,
        error: RpcError,
    },
    Event {
        id: String,
        #[cfg_attr(test, ts(type = "unknown"))]
        event: serde_json::Value,
    },
}

#[derive(Debug, Serialize, Clone)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "rpc.ts"))]
pub struct RpcError {
    pub code: ErrorCode,
    pub message: String,
}

#[derive(Debug, Serialize, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "rpc.ts"))]
#[serde(rename_all = "camelCase")]
pub enum ErrorCode {
    BadRequest,
    NotFound,
    Internal,
}

#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "rpc.ts"))]
pub struct IdParams {
    pub id: i64,
}

#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "rpc.ts"))]
pub struct UnsubscribeParams {
    pub id: String,
}

#[derive(Debug, Deserialize, Default)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "rpc.ts"))]
#[serde(rename_all = "camelCase", default)]
pub struct EventsParams {
    /// One tracked container's events; all when unset.
    #[cfg_attr(test, ts(optional))]
    pub container: Option<i64>,
    /// Where the page starts: pass back `nextCursor` of the previous page; omit for the newest page. Opaque.
    #[cfg_attr(test, ts(optional))]
    pub cursor: Option<String>,
    /// 1 to 500; 100 when unset.
    #[cfg_attr(test, ts(optional))]
    pub limit: Option<i64>,
    #[cfg_attr(test, ts(optional))]
    pub severities: Option<Vec<Severity>>,
    #[cfg_attr(test, ts(optional))]
    pub kinds: Option<Vec<crate::state::Kind>>,
}

#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "rpc.ts"))]
pub enum Range {
    #[serde(rename = "24h")]
    Day,
    #[serde(rename = "7d")]
    Week,
    #[serde(rename = "30d")]
    Month,
    #[serde(rename = "90d")]
    Quarter,
}

impl Range {
    /// The width of a bucket and how many there are.
    pub fn buckets(self) -> (i64, usize) {
        const HOUR: i64 = 3_600_000;
        match self {
            Self::Day => (HOUR / 2, 48),
            Self::Week => (2 * HOUR, 84),
            Self::Month => (8 * HOUR, 90),
            Self::Quarter => (24 * HOUR, 90),
        }
    }
}

#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "rpc.ts"))]
pub struct TimelineParams {
    pub range: Range,
}

#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "model.ts"))]
#[serde(rename_all = "camelCase")]
pub struct Meta {
    /// Contmon's version: `0.2.0`, or `0.2.0-dev+abc1234` for a build of main.
    pub version: String,
    pub docker: DockerInfo,
    pub settings: SettingsInfo,
}

#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "model.ts"))]
#[serde(rename_all = "camelCase")]
pub struct DockerInfo {
    pub connected: bool,
    pub version: String,
    pub error: Option<String>,
    pub since: i64,
}

#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "model.ts"))]
#[serde(rename_all = "camelCase")]
pub struct SettingsInfo {
    pub loop_restarts: i64,
    pub loop_window: i64,
    pub loop_heal: i64,
    pub archive_after: i64,
    pub retention: i64,
}

/// How a tracked container is doing, all considered.
#[derive(Debug, Serialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "model.ts"))]
#[serde(rename_all = "camelCase")]
pub enum Condition {
    Ok,
    /// Something to look at: restarts today, stopped, a newer image pulled but not running.
    Notice,
    Warning,
    Critical,
}

/// Something that is wrong (or noteworthy) now.
#[derive(Debug, Serialize, Clone)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "model.ts"))]
#[serde(rename_all = "camelCase")]
pub struct Issue {
    pub condition: Condition,
    pub title: String,
    pub detail: Option<String>,
    pub since: Option<i64>,
}

/// A tracked container, as lists show it.
#[derive(Debug, Serialize, Clone)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "model.ts"))]
#[serde(rename_all = "camelCase")]
pub struct ContainerRow {
    pub id: i64,
    pub key: String,
    pub name: String,
    pub project: Option<String>,
    pub service: Option<String>,
    pub role: Role,
    pub status: Status,
    pub status_since: i64,
    pub condition: Condition,
    pub issues: Vec<Issue>,
    pub archived: bool,
    pub first_seen: i64,
    /// The Docker container that says what it's doing.
    pub container_id: Option<String>,
    pub image: Option<ImageRef>,
    pub update_available: Option<ImageRef>,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub exit_code: Option<i64>,
    pub health: Option<String>,
    pub has_healthcheck: bool,
    /// Automatic restarts in the last day.
    pub restarts: i64,
    pub last_restart: Option<i64>,
    pub loop_since: Option<i64>,
    pub loop_restarts: i64,
    pub grade: Option<String>,
    pub score: Option<i64>,
    pub user: Option<String>,
    pub read_only: Option<bool>,
    pub memory: Option<i64>,
    pub restart_policy: Option<String>,
    pub image_size: Option<i64>,
    pub mounts: i64,
}

#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "model.ts"))]
#[serde(rename_all = "camelCase")]
pub struct ContainerDetail {
    pub row: ContainerRow,
    pub current: Option<InstanceView>,
    /// The containers it has had, newest first: what ran when, with which image.
    pub history: Vec<HistoryItem>,
}

#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "model.ts"))]
#[serde(rename_all = "camelCase")]
pub struct InstanceView {
    pub id: String,
    pub name: String,
    pub created: i64,
    pub state: String,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub exit_code: Option<i64>,
    pub oom_killed: bool,
    pub restart_count: i64,
    pub health: Option<String>,
    pub health_output: Option<String>,
    pub image: ImageRef,
    pub image_info: Option<ImageView>,
    pub snapshot: Snapshot,
    pub audit: Audit,
}

#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "model.ts"))]
#[serde(rename_all = "camelCase")]
pub struct ImageView {
    pub tags: Vec<String>,
    pub digests: Vec<String>,
    pub size: i64,
    pub created: Option<i64>,
    pub version: Option<String>,
    pub revision: Option<String>,
    pub source: Option<String>,
}

#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "model.ts"))]
#[serde(rename_all = "camelCase")]
pub struct HistoryItem {
    pub id: String,
    pub name: String,
    pub created: i64,
    pub removed: Option<i64>,
    pub image: ImageRef,
    pub exit_code: Option<i64>,
    pub restart_count: i64,
}

#[derive(Debug, Serialize, Clone)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "model.ts"))]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub id: i64,
    /// The tracked container.
    pub container: i64,
    /// Its name, now.
    pub name: String,
    /// The Docker container.
    pub container_id: Option<String>,
    pub ts: i64,
    pub kind: crate::state::Kind,
    pub severity: Severity,
    pub message: String,
    /// Depends on the kind: `old`/`new` images of `imageUpdated`, `changes` of `configChanged`, `exitCode` of
    /// `exited`, ...; `missed` when it happened while Contmon wasn't watching.
    #[cfg_attr(test, ts(type = "Record<string, unknown> | null"))]
    pub data: serde_json::Value,
}

#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "model.ts"))]
#[serde(rename_all = "camelCase")]
pub struct EventPage {
    /// Newest first: by time, then by id.
    pub events: Vec<Event>,
    /// Where the next page starts, for `cursor`; only when this page is full. The next page may still be empty.
    pub next_cursor: Option<String>,
}

#[derive(Debug, Serialize, Clone)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "model.ts"))]
#[serde(rename_all = "camelCase")]
pub struct LiveEvent {
    /// Tracked containers that changed.
    pub containers: Vec<i64>,
    pub events: Vec<Event>,
}

/// How a stretch of time went, worst first.
#[derive(Debug, Serialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "model.ts"))]
#[serde(rename_all = "camelCase")]
pub enum Class {
    /// Unhealthy, failing, looping.
    Bad,
    /// Starting, restarting, stopped, paused.
    Warn,
    /// Nobody watched.
    Unknown,
    /// Running fine.
    Ok,
    /// A one-shot that completed: idle, fine.
    Done,
    /// No container, or never started.
    Off,
    /// Before it was first seen.
    None,
}

#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "model.ts"))]
#[serde(rename_all = "camelCase")]
pub struct Timeline {
    pub from: i64,
    pub to: i64,
    /// The width of a bucket.
    pub bucket: i64,
    pub rows: Vec<TimelineRow>,
}

#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "model.ts"))]
#[serde(rename_all = "camelCase")]
pub struct TimelineRow {
    pub container: i64,
    /// The worst class of each bucket, oldest first.
    pub buckets: Vec<Class>,
    /// The share (0..=1000) of each bucket's watched time it ran fine; `null` with nothing to say.
    pub up: Vec<Option<i64>>,
    /// The same for the whole period, in per mille.
    pub availability: Option<i64>,
}
