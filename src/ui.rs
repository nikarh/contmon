//! Answers the UI's calls (see [`crate::api`]) from the state in memory and the database.

use std::collections::HashMap;

use serde::Serialize;
use serde_json::Value;

use crate::api::{
    Call, Class, Condition, ContainerDetail, ContainerRow, DockerInfo, ErrorCode, Event, EventPage,
    EventsParams, HistoryItem, ImageView, InstanceView, Issue, LiveEvent, Meta, RpcError,
    SettingsInfo, Timeline, TimelineRow,
};
use crate::db::{Cursor, EventQuery, EventRow};
use crate::identity::Role;
use crate::monitor::{Live, Shared};
use crate::state::{Instance, Kind, Settings, Severity, Slot, State, Status};
use crate::time::now_ms;

const DAY: i64 = 86_400_000;

fn internal(e: impl std::fmt::Display) -> RpcError {
    RpcError {
        code: ErrorCode::Internal,
        message: e.to_string(),
    }
}

fn json(value: impl Serialize) -> Result<Value, RpcError> {
    serde_json::to_value(value).map_err(internal)
}

fn locked() -> RpcError {
    internal("the state is unavailable")
}

pub async fn call(shared: &Shared, call: Call) -> Result<Value, RpcError> {
    match call {
        Call::MetaGet => json(meta(shared)?),
        Call::ContainersList => {
            let state = shared.state.read().map_err(|_| locked())?;
            let now = now_ms();
            json(
                state
                    .slots
                    .values()
                    .map(|s| row(&state, s, now))
                    .collect::<Vec<_>>(),
            )
        }
        Call::ContainerGet(p) => json(detail(shared, p.id).await?),
        Call::ContainerArchive(p) => {
            archive(shared, p.id).await?;
            Ok(Value::Null)
        }
        Call::EventsList(p) => json(events(shared, p).await?),
        Call::TimelineGet(p) => {
            let (bucket, count) = p.range.buckets();
            json(timeline(shared, bucket, count, now_ms()).await?)
        }
        // Answered by the RPC loop itself.
        Call::LiveSubscribe | Call::Unsubscribe(_) => Ok(Value::Null),
    }
}

async fn archive(shared: &Shared, id: i64) -> Result<(), RpcError> {
    let (writes, slots) = {
        let mut state = shared.state.write().map_err(|_| locked())?;
        if !state.slots.contains_key(&id) {
            return Err(RpcError {
                code: ErrorCode::NotFound,
                message: format!("no container {id}"),
            });
        }
        let fx = state.dismiss(id).ok_or_else(|| RpcError {
            code: ErrorCode::BadRequest,
            message: "it still has a container".to_owned(),
        })?;
        crate::monitor::materialize(&mut state, fx)
    };
    shared.persist(writes, slots).await;
    Ok(())
}

fn meta(shared: &Shared) -> Result<Meta, RpcError> {
    let docker = shared.docker.read().map_err(|_| locked())?.clone();
    let state = shared.state.read().map_err(|_| locked())?;
    let s = &state.settings;
    Ok(Meta {
        version: env!("CONTMON_VERSION").to_owned(),
        docker: DockerInfo {
            connected: docker.connected,
            version: docker.version,
            error: docker.error,
            since: docker.since,
        },
        settings: SettingsInfo {
            loop_restarts: i64::try_from(s.loop_restarts).unwrap_or(i64::MAX),
            loop_window: s.loop_window,
            loop_heal: s.loop_heal,
            archive_after: s.archive_after,
            retention: shared.retention,
        },
    })
}

fn duration(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    match s {
        ..60 => format!("{s}s"),
        60..3600 => format!("{}m", s / 60),
        3600..86_400 => format!("{}h {}m", s / 3600, (s % 3600) / 60),
        _ => format!("{}d {}h", s / 86_400, (s % 86_400) / 3600),
    }
}

/// What is wrong with a tracked container now, worst first.
#[expect(clippy::too_many_lines, reason = "one status after another")]
pub fn issues(
    slot: &Slot,
    current: Option<&Instance>,
    settings: &Settings,
    now: i64,
) -> Vec<Issue> {
    let mut issues = Vec::new();
    let mut add = |condition, title: &str, detail: Option<String>, since: Option<i64>| {
        issues.push(Issue {
            condition,
            title: title.to_owned(),
            detail,
            since,
        });
    };
    let since = Some(slot.status_since);
    let exit = current.and_then(|c| c.exit_code);
    let oneshot = slot.role == Role::Oneshot;
    match slot.status {
        Status::Looping => add(
            Condition::Critical,
            "Restart loop",
            Some(format!(
                "{} restarts in {}{}",
                slot.loop_restarts,
                duration(now - slot.loop_since.unwrap_or(now)),
                slot.last_exit
                    .map_or_default(|c| format!(", last exit code {c}"))
            )),
            slot.loop_since,
        ),
        Status::Unhealthy => add(
            Condition::Critical,
            "Health check failing",
            current.and_then(|c| c.health_output.clone()),
            since,
        ),
        Status::Failed => {
            let oom = current.is_some_and(|c| c.oom_killed);
            let title = match (oneshot, oom) {
                (_, true) => "Killed: out of memory",
                (true, false) => "Last run failed",
                (false, false) => "Exited with an error",
            };
            add(
                Condition::Critical,
                title,
                exit.map(|c| format!("Exit code {c}")),
                since,
            );
        }
        Status::Restarting => add(Condition::Warning, "Restarting", None, since),
        Status::Starting if now - slot.status_since > settings.starting_grace => add(
            Condition::Warning,
            "Health check not passed yet",
            Some(format!(
                "Starting for {}",
                duration(now - slot.status_since)
            )),
            since,
        ),
        Status::Stopped if !oneshot => add(
            Condition::Warning,
            "Stopped",
            exit.map(|c| format!("Exit code {c}")),
            since,
        ),
        Status::Stopped => add(
            Condition::Notice,
            "Stopped before completing",
            exit.map(|c| format!("Exit code {c}")),
            since,
        ),
        Status::Paused => add(Condition::Warning, "Paused", None, since),
        Status::Created if !oneshot => add(Condition::Notice, "Never started", None, since),
        Status::Absent if !slot.archived(now, settings) => add(
            if oneshot {
                Condition::Notice
            } else {
                Condition::Warning
            },
            "Removed",
            Some("No container".into()),
            slot.empty_since,
        ),
        _ => {}
    }
    let restarts = i64::try_from(slot.restarts.len()).unwrap_or(i64::MAX);
    if slot.status != Status::Looping && restarts > 0 {
        let last = slot.restarts.back().copied();
        add(
            if restarts > 1 {
                Condition::Warning
            } else {
                Condition::Notice
            },
            if restarts > 1 {
                "Restarted today"
            } else {
                "Restarted once today"
            },
            Some(format!(
                "{restarts} automatic restart{} in 24 hours",
                if restarts == 1 { "" } else { "s" }
            )),
            last,
        );
    }
    if let Some(oom) = slot.last_oom
        && now - oom < DAY
        && slot.status != Status::Failed
    {
        add(
            Condition::Warning,
            "Ran out of memory",
            current.and_then(|c| {
                (c.snapshot.memory > 0)
                    .then(|| format!("Limit {} MiB", c.snapshot.memory / 1024 / 1024))
            }),
            Some(oom),
        );
    }
    if let Some(update) = &slot.update_available {
        add(
            Condition::Notice,
            "Newer image pulled",
            Some(match &update.version {
                Some(v) => format!("{} {v} isn't running yet", update.reference),
                None => format!("{} isn't running yet", update.reference),
            }),
            None,
        );
    }
    issues.sort_by_key(|i| std::cmp::Reverse(i.condition));
    issues
}

pub fn row(state: &State, slot: &Slot, now: i64) -> ContainerRow {
    let current = slot.primary(&state.containers);
    let issues = issues(slot, current, &state.settings, now);
    let condition = issues.first().map_or(Condition::Ok, |i| i.condition);
    let snapshot = current.map(|c| &c.snapshot);
    ContainerRow {
        id: slot.id,
        key: slot.key.clone(),
        name: slot.name.clone(),
        project: slot.project.clone(),
        service: slot.service.clone(),
        role: slot.role,
        status: slot.status,
        status_since: slot.status_since,
        condition,
        issues,
        archived: slot.archived(now, &state.settings),
        first_seen: slot.first_seen,
        container_id: current.map(|c| c.id.clone()),
        image: current
            .map(|c| c.image.clone())
            .or_else(|| slot.last.as_ref().map(|l| l.image.clone())),
        update_available: slot.update_available.clone(),
        started_at: current.and_then(|c| c.started_at),
        finished_at: current.and_then(|c| c.finished_at),
        exit_code: current.and_then(|c| c.exit_code),
        health: current.and_then(|c| c.health.clone()),
        has_healthcheck: snapshot.is_some_and(|s| s.healthcheck.is_some()),
        restarts: i64::try_from(slot.restarts.len()).unwrap_or(i64::MAX),
        last_restart: slot.restarts.back().copied(),
        loop_since: slot.loop_since,
        loop_restarts: slot.loop_restarts,
        grade: current.map(|c| c.audit.grade.clone()),
        score: current.map(|c| c.audit.score),
        user: snapshot.map(|s| s.user.clone()),
        read_only: snapshot.map(|s| s.read_only),
        memory: snapshot.map(|s| s.memory),
        restart_policy: snapshot.map(|s| s.restart.clone()),
        image_size: current
            .and_then(|c| state.images.get(&c.image.id))
            .map(|i| i.size),
        mounts: snapshot.map_or(0, |s| i64::try_from(s.mounts.len()).unwrap_or(0)),
    }
}

async fn detail(shared: &Shared, id: i64) -> Result<ContainerDetail, RpcError> {
    let (row, current) = {
        let state = shared.state.read().map_err(|_| locked())?;
        let slot = state.slots.get(&id).ok_or_else(|| RpcError {
            code: ErrorCode::NotFound,
            message: format!("no container {id}"),
        })?;
        let row = row(&state, slot, now_ms());
        let current = slot.primary(&state.containers).map(|c| {
            let image = state.images.get(&c.image.id).map(|i| ImageView {
                tags: i.tags.clone(),
                digests: i.digests.clone(),
                size: i.size,
                created: i.created,
                version: i.version.clone(),
                revision: i.revision.clone(),
                source: i.source.clone(),
            });
            InstanceView {
                id: c.id.clone(),
                name: c.name.clone(),
                created: c.created,
                state: c.state.clone(),
                started_at: c.started_at,
                finished_at: c.finished_at,
                exit_code: c.exit_code,
                oom_killed: c.oom_killed,
                restart_count: c.restart_count,
                health: c.health.clone(),
                health_output: c.health_output.clone(),
                image: c.image.clone(),
                image_info: image,
                snapshot: c.snapshot.clone(),
                audit: c.audit.clone(),
            }
        });
        (row, current)
    };
    let history = shared
        .db
        .history(id, 100)
        .await
        .map_err(internal)?
        .into_iter()
        .map(|c| HistoryItem {
            id: c.id,
            name: c.name,
            created: c.created,
            removed: c.removed,
            image: c.image,
            exit_code: c.exit_code,
            restart_count: c.restart_count,
        })
        .collect();
    Ok(ContainerDetail {
        row,
        current,
        history,
    })
}

/// Events as the UI shows them, with the names of their containers.
pub fn to_events(state: &State, rows: Vec<EventRow>) -> Vec<Event> {
    rows.into_iter()
        .map(|r| Event {
            id: r.id,
            container: r.slot,
            name: state
                .slots
                .get(&r.slot)
                .map_or_else(String::new, |s| s.name.clone()),
            container_id: r.container,
            ts: r.ts,
            kind: Kind::parse(&r.kind).unwrap_or(Kind::Created),
            severity: Severity::parse(&r.severity),
            message: r.message,
            data: serde_json::from_str(&r.data).unwrap_or(Value::Null),
        })
        .collect()
}

async fn events(shared: &Shared, p: EventsParams) -> Result<EventPage, RpcError> {
    let limit = p.limit.unwrap_or(100).clamp(1, 500);
    let after = p
        .cursor
        .map(|c| c.parse::<Cursor>())
        .transpose()
        .map_err(|e| RpcError {
            code: ErrorCode::BadRequest,
            message: e.to_string(),
        })?;
    let query = EventQuery {
        slot: p.container,
        after,
        limit,
        severities: p
            .severities
            .unwrap_or_default()
            .into_iter()
            .map(|s| s.as_str().to_owned())
            .collect(),
        kinds: p
            .kinds
            .unwrap_or_default()
            .into_iter()
            .map(|k| k.as_str().to_owned())
            .collect(),
    };
    let rows = shared.db.events(&query).await.map_err(internal)?;
    let full = i64::try_from(rows.len()).unwrap_or(i64::MAX) >= limit;
    let next_cursor = rows
        .last()
        .filter(|_| full)
        .map(|r| Cursor { ts: r.ts, id: r.id }.to_string());
    let state = shared.state.read().map_err(|_| locked())?;
    Ok(EventPage {
        events: to_events(&state, rows),
        next_cursor,
    })
}

pub fn live_event(shared: &Shared, live: Live) -> Option<LiveEvent> {
    let state = shared.state.read().ok()?;
    Some(LiveEvent {
        containers: live.slots,
        events: to_events(&state, live.events),
    })
}

fn class(status: Status, role: Role) -> Class {
    match status {
        Status::Running => Class::Ok,
        Status::Completed => Class::Done,
        Status::Stopped => {
            if role == Role::Oneshot {
                Class::Off
            } else {
                Class::Warn
            }
        }
        Status::Starting | Status::Restarting | Status::Paused => Class::Warn,
        Status::Unhealthy | Status::Looping | Status::Failed => Class::Bad,
        Status::Created | Status::Absent => Class::Off,
        Status::Unknown => Class::Unknown,
    }
}

/// The status of every tracked container over `count` buckets of `bucket` ms, ending with the one now is in.
async fn timeline(
    shared: &Shared,
    bucket: i64,
    count: usize,
    now: i64,
) -> Result<Timeline, RpcError> {
    let n = i64::try_from(count).unwrap_or(0);
    let to = (now / bucket + 1) * bucket;
    let from = to - n * bucket;
    let spans = shared.db.spans(from, now).await.map_err(internal)?;
    let roles: HashMap<i64, Role> = {
        let state = shared.state.read().map_err(|_| locked())?;
        state.slots.values().map(|s| (s.id, s.role)).collect()
    };
    let mut by_slot: HashMap<i64, Vec<(i64, Status)>> = HashMap::new();
    for (slot, start, status) in spans {
        by_slot.entry(slot).or_default().push((start, status));
    }
    let mut rows: Vec<TimelineRow> = by_slot
        .into_iter()
        .filter_map(|(slot, spans)| {
            let role = *roles.get(&slot)?;
            Some(timeline_row(slot, role, &spans, from, bucket, count, now))
        })
        .collect();
    rows.sort_by_key(|r| r.container);
    Ok(Timeline {
        from,
        to,
        bucket,
        rows,
    })
}

/// Buckets one container's spans (sorted, the first possibly starting before `from`).
pub fn timeline_row(
    slot: i64,
    role: Role,
    spans: &[(i64, Status)],
    from: i64,
    bucket: i64,
    count: usize,
    now: i64,
) -> TimelineRow {
    // Time per class in each bucket.
    let mut time: Vec<HashMap<Class, i64>> = vec![HashMap::new(); count];
    for (i, (start, status)) in spans.iter().enumerate() {
        let end = spans.get(i + 1).map_or(now, |(next, _)| *next);
        let (start, end) = ((*start).max(from), end.min(now));
        if end <= start {
            continue;
        }
        let class = class(*status, role);
        let mut at = start;
        while at < end {
            let index = (at - from) / bucket;
            let bucket_end = from + (index + 1) * bucket;
            let until = end.min(bucket_end);
            if let Some(slot) = usize::try_from(index).ok().and_then(|i| time.get_mut(i)) {
                *slot.entry(class).or_default() += until - at;
            }
            at = until;
        }
    }
    let (mut up_total, mut watched_total) = (0, 0);
    let mut buckets = Vec::with_capacity(count);
    let mut up = Vec::with_capacity(count);
    for classes in &time {
        // Any trouble shows, however short; otherwise what the bucket was mostly.
        let worst = classes
            .iter()
            .filter(|(c, t)| **t > 0 && matches!(c, Class::Bad | Class::Warn))
            .map(|(c, _)| *c)
            .min()
            .or_else(|| {
                classes
                    .iter()
                    .filter(|(_, t)| **t > 0)
                    .max_by_key(|(c, t)| (**t, std::cmp::Reverse(**c)))
                    .map(|(c, _)| *c)
            })
            .unwrap_or(Class::None);
        buckets.push(worst);
        // Availability counts the time it was meant to run and was watched.
        let ok = classes.get(&Class::Ok).copied().unwrap_or(0)
            + classes.get(&Class::Done).copied().unwrap_or(0);
        let watched: i64 = classes
            .iter()
            .filter(|(c, _)| matches!(c, Class::Ok | Class::Done | Class::Warn | Class::Bad))
            .map(|(_, t)| *t)
            .sum();
        up_total += ok;
        watched_total += watched;
        up.push((watched > 0).then(|| ok * 1000 / watched));
    }
    TimelineRow {
        container: slot,
        buckets,
        up,
        availability: (watched_total > 0).then(|| up_total * 1000 / watched_total),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buckets_take_the_worst() {
        let spans = [
            (0, Status::Running),
            (150, Status::Failed),
            (160, Status::Running),
            (300, Status::Unknown),
        ];
        let row = timeline_row(1, Role::Service, &spans, 100, 100, 4, 450);
        assert_eq!(
            row.buckets,
            [Class::Bad, Class::Ok, Class::Unknown, Class::Unknown]
        );
        assert_eq!(row.up, [Some(900), Some(1000), None, None]);
        assert_eq!(row.availability, Some(950));
        // Before the first span: nothing.
        let row = timeline_row(
            1,
            Role::Service,
            &[(250, Status::Running)],
            100,
            100,
            3,
            400,
        );
        assert_eq!(row.buckets, [Class::None, Class::Ok, Class::Ok]);
    }
}
