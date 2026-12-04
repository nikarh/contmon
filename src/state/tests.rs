//! Sequences of what Docker reports, as Docker reports them, and what they amount to.

use std::collections::BTreeMap;

use super::*;
use crate::model::{Actor, Health as DockerHealth, HealthLog};

const T0: i64 = 1_800_000_000_000;

fn iso(ms: i64) -> String {
    // Minutes and seconds are enough for the tests: offsets from T0, rendered back by the parser's inverse.
    let secs = ms / 1000;
    let millis = ms % 1000;
    let days = secs / 86_400;
    let rem = secs % 86_400;
    // 2027-01-15 is day 20833 since the epoch; T0 is within it.
    let (y, m, d) = civil(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{millis:03}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[test]
fn iso_round_trips() {
    assert_eq!(parse_rfc3339(&iso(T0 + 1234)), Some(T0 + 1234));
}

/// A Docker host as far as the tests need one: containers, and the events their changes cause.
struct Host {
    state: State,
    now: i64,
    docker: BTreeMap<String, Inspect>,
    events: Vec<NewEvent>,
    effects: Vec<Effect>,
    /// The status timeline as storage keeps it: a row per slot and start, a later write at the same start replacing
    /// the earlier one.
    spans: BTreeMap<(i64, i64), Status>,
}

fn labels(project: Option<&str>, service: &str) -> BTreeMap<String, String> {
    let mut labels = BTreeMap::new();
    if let Some(project) = project {
        labels.insert(identity::PROJECT.into(), project.into());
        labels.insert(identity::SERVICE.into(), service.into());
        labels.insert("com.docker.compose.container-number".into(), "1".into());
    }
    labels
}

impl Host {
    fn new() -> Self {
        Self {
            state: State::new(Settings::default()),
            now: T0,
            docker: BTreeMap::new(),
            events: Vec::new(),
            effects: Vec::new(),
            spans: BTreeMap::new(),
        }
    }

    /// Takes the timeline's rows from effects, as storage would.
    fn record(&mut self, fx: &[Effect]) {
        for effect in fx {
            if let Effect::Span { slot, status, at } = effect {
                self.spans.insert((*slot, *at), *status);
            }
        }
    }

    /// The status the timeline shows a slot in now: its latest row.
    fn shown(&self, key: &str) -> Option<Status> {
        let id = self.state.by_key[key];
        self.spans
            .range((id, i64::MIN)..=(id, i64::MAX))
            .next_back()
            .map(|(_, status)| *status)
    }

    /// The timeline never disagrees with a slot's status: its latest row is that status.
    fn check_timeline(&self) {
        for slot in self.state.slots.values() {
            let latest = self
                .spans
                .range((slot.id, i64::MIN)..=(slot.id, i64::MAX))
                .next_back();
            if let Some(((_, at), status)) = latest {
                assert_eq!(
                    *status, slot.status,
                    "{}: the timeline's latest row (at {at}) says {status:?}, the slot is {:?}",
                    slot.key, slot.status
                );
            }
        }
    }

    fn wait(&mut self, ms: i64) {
        self.now += ms;
    }

    fn image(id: &str, version: &str) -> ImageInfo {
        ImageInfo {
            id: id.into(),
            tags: vec!["example/app:latest".into()],
            digests: vec![format!("example/app@sha256:{id}digest")],
            version: Some(version.into()),
            ..ImageInfo::default()
        }
    }

    fn observe(&mut self, observation: Observation) {
        let fx = self.state.apply(observation, self.now);
        for effect in &fx {
            if let Effect::Event(event) = effect {
                self.events.push(event.clone());
            }
        }
        self.record(&fx);
        self.effects.extend(fx);
        self.check_timeline();
    }

    fn send(&mut self, id: &str, action: &str, attributes: &[(&str, &str)]) {
        let inspect = self.docker.get(id).cloned();
        let mut attrs: BTreeMap<String, String> =
            inspect.as_ref().map_or_default(|i| i.config.labels.clone());
        if let Some(i) = &inspect {
            attrs.insert("name".into(), i.name().into());
        }
        for (k, v) in attributes {
            attrs.insert((*k).into(), (*v).into());
        }
        let image = inspect.as_ref().map(|i| Self::image(&i.image, "1"));
        let event = DockerEvent {
            kind: "container".into(),
            action: action.into(),
            actor: Actor {
                id: id.into(),
                attributes: attrs,
            },
            time_nano: self.now * 1_000_000,
        };
        self.observe(Observation::Event(event, Observed { inspect, image }));
    }

    fn create(
        &mut self,
        id: &str,
        name: &str,
        project: Option<&str>,
        service: &str,
        image: &str,
        restart: &str,
    ) {
        let mut inspect = crate::model::tests::inspect();
        inspect.id = id.into();
        inspect.name = format!("/{name}");
        inspect.created = iso(self.now);
        inspect.image = image.into();
        inspect.config.image = "example/app:latest".into();
        inspect.config.labels = labels(project, service);
        inspect.host_config.restart_policy.name = restart.into();
        inspect.state = crate::model::State {
            status: "created".into(),
            started_at: "0001-01-01T00:00:00Z".into(),
            finished_at: "0001-01-01T00:00:00Z".into(),
            ..Default::default()
        };
        self.docker.insert(id.into(), inspect);
        self.send(id, "create", &[]);
    }

    /// A container Docker creates while Contmon doesn't see it happen: no event, only its existence.
    fn create_unseen(&mut self, id: &str, name: &str, project: Option<&str>, service: &str) {
        let mut inspect = crate::model::tests::inspect();
        inspect.id = id.into();
        inspect.name = format!("/{name}");
        inspect.created = iso(self.now);
        inspect.image = "sha256:img1".into();
        inspect.config.image = "example/app:latest".into();
        inspect.config.labels = labels(project, service);
        inspect.host_config.restart_policy.name = "unless-stopped".into();
        inspect.state = crate::model::State {
            status: "created".into(),
            started_at: "0001-01-01T00:00:00Z".into(),
            finished_at: "0001-01-01T00:00:00Z".into(),
            ..Default::default()
        };
        self.docker.insert(id.into(), inspect);
    }

    fn with(&mut self, id: &str, f: impl FnOnce(&mut Inspect)) {
        if let Some(i) = self.docker.get_mut(id) {
            f(i);
        }
    }

    fn start(&mut self, id: &str) {
        let now = iso(self.now);
        self.with(id, |i| {
            i.state.status = "running".into();
            i.state.running = true;
            i.state.started_at = now;
        });
        self.send(id, "start", &[]);
    }

    fn die(&mut self, id: &str, code: i64, restarting: bool) {
        let now = iso(self.now);
        self.with(id, |i| {
            i.state.status = if restarting { "restarting" } else { "exited" }.into();
            i.state.running = false;
            i.state.exit_code = code;
            i.state.finished_at = now;
        });
        self.send(id, "die", &[("exitCode", &code.to_string())]);
    }

    /// A crash the restart policy restarts from.
    fn crash(&mut self, id: &str, code: i64) {
        self.die(id, code, true);
        self.wait(1000);
        self.with(id, |i| i.restart_count += 1);
        self.start(id);
    }

    fn stop(&mut self, id: &str) {
        self.send(id, "kill", &[("signal", "15")]);
        self.die(id, 143, false);
        self.send(id, "stop", &[]);
    }

    fn destroy(&mut self, id: &str) {
        self.docker.remove(id);
        self.send(id, "destroy", &[]);
    }

    fn rename(&mut self, id: &str, to: &str) {
        let old = self.docker.get(id).map_or_default(|i| i.name.clone());
        self.with(id, |i| i.name = format!("/{to}"));
        self.send(id, "rename", &[("oldName", &old)]);
    }

    fn health(&mut self, id: &str, status: &str) {
        self.with(id, |i| {
            i.state.health = Some(DockerHealth {
                status: status.into(),
                failing_streak: 0,
                log: vec![HealthLog {
                    exit_code: i64::from(status == "unhealthy"),
                    output: if status == "unhealthy" {
                        "connection refused".into()
                    } else {
                        "ok".into()
                    },
                    ..Default::default()
                }],
            });
        });
        self.send(id, &format!("health_status: {status}"), &[]);
    }

    fn tick(&mut self) {
        self.observe(Observation::Tick);
    }

    fn slot(&self, key: &str) -> &Slot {
        let id = self.state.by_key[key];
        &self.state.slots[&id]
    }

    /// The kinds of events since the last call.
    fn take(&mut self) -> Vec<(Kind, Severity)> {
        self.effects.clear();
        self.events
            .drain(..)
            .map(|e| (e.kind, e.severity))
            .collect()
    }

    /// A full comparison with Docker.
    fn sync(&mut self) {
        let all = self
            .docker
            .values()
            .map(|i| (i.clone(), Some(Self::image(&i.image, "1"))))
            .collect();
        self.observe(Observation::Sync(all));
    }

    /// Contmon stops now and starts `after` later: the state as storage keeps it, what happened meanwhile unknown
    /// until the first comparison.
    fn restart(&mut self, after: i64) {
        let slots: Vec<Slot> = self
            .state
            .slots
            .values()
            .map(|s| serde_json::from_value(serde_json::to_value(s).unwrap()).unwrap())
            .collect();
        let containers: Vec<Instance> = self
            .state
            .containers
            .values()
            .map(|c| serde_json::from_value(serde_json::to_value(c).unwrap()).unwrap())
            .collect();
        let images = std::mem::take(&mut self.state.images);
        let mut state = State::new(self.state.settings.clone());
        for slot in slots {
            state.restore_slot(slot);
        }
        for container in containers {
            state.restore_container(container);
        }
        state.images = images;
        self.state = state;
        let stopped = self.now;
        self.wait(after);
        let fx = self.state.unknown_since(stopped);
        self.record(&fx);
        self.effects.extend(fx);
        self.check_timeline();
    }

    /// The alerts of the events since the last call.
    fn take_alerts(&mut self) -> Vec<crate::notify::Alert> {
        self.take_events()
            .iter()
            .filter_map(|e| crate::notify::classify(e.kind, e.severity, &e.data))
            .collect()
    }

    fn take_events(&mut self) -> Vec<NewEvent> {
        self.effects.clear();
        std::mem::take(&mut self.events)
    }
}

const APP: &str = "compose:site/app";

#[test]
fn first_start() {
    let mut h = Host::new();
    h.create(
        "c1",
        "app",
        Some("site"),
        "app",
        "sha256:img1",
        "unless-stopped",
    );
    h.start("c1");
    assert_eq!(
        h.take(),
        [
            (Kind::Created, Severity::Info),
            (Kind::Started, Severity::Info)
        ]
    );
    assert_eq!(h.slot(APP).status, Status::Running);
    assert_eq!(h.slot(APP).name, "app");
    assert_eq!(h.slot(APP).role, Role::Service);
}

/// Compose: the new container under `<old id>_<name>`, the old one stopped and removed, the new one renamed and
/// started.
#[test]
fn compose_recreation_with_a_new_image() {
    let mut h = Host::new();
    h.create(
        "old000000000aaaa",
        "app",
        Some("site"),
        "app",
        "sha256:img1",
        "unless-stopped",
    );
    h.start("old000000000aaaa");
    h.take();
    h.wait(60_000);
    h.create(
        "new0000000000bbb",
        "old000000000_app",
        Some("site"),
        "app",
        "sha256:img2",
        "unless-stopped",
    );
    h.stop("old000000000aaaa");
    h.destroy("old000000000aaaa");
    h.rename("new0000000000bbb", "app");
    h.start("new0000000000bbb");
    let events = h.take_events();
    let kinds: Vec<Kind> = events.iter().map(|e| e.kind).collect();
    assert_eq!(kinds, [Kind::ImageUpdated, Kind::Exited, Kind::Started]);
    let update = &events[0];
    assert_eq!(update.data["old"]["id"], "sha256:img1");
    assert_eq!(
        update.data["old"]["pin"],
        "example/app@sha256:sha256:img1digest"
    );
    assert_eq!(update.data["new"]["id"], "sha256:img2");
    // The old container's stop is a stop, not a crash.
    assert_eq!(events[1].severity, Severity::Info);
    assert!(
        events[1].message.starts_with("Stopped for its replacement"),
        "{}",
        events[1].message
    );
    let slot = h.slot(APP);
    assert_eq!(slot.status, Status::Running);
    assert_eq!(slot.name, "app");
    assert_eq!(slot.containers, ["new0000000000bbb"]);
    // Nothing reported as removed: a container replaced it.
    h.wait(5 * MINUTE);
    h.tick();
    assert_eq!(h.take(), []);
}

/// An image updater: the old container stopped and removed first, the new one created under a random name, renamed
/// and started.
#[test]
fn updater_recreation() {
    let mut h = Host::new();
    h.create(
        "c1",
        "app",
        Some("site"),
        "app",
        "sha256:img1",
        "unless-stopped",
    );
    h.start("c1");
    h.take();
    h.wait(DAY);
    h.stop("c1");
    h.destroy("c1");
    h.wait(1000);
    h.create(
        "c2",
        "vibrant_lovelace",
        Some("site"),
        "app",
        "sha256:img2",
        "unless-stopped",
    );
    h.rename("c2", "app");
    h.start("c2");
    h.wait(5 * MINUTE);
    h.tick();
    let kinds: Vec<Kind> = h.take().into_iter().map(|(k, _)| k).collect();
    assert_eq!(kinds, [Kind::Exited, Kind::ImageUpdated, Kind::Started]);
    assert_eq!(h.slot(APP).name, "app");
    assert_eq!(h.state.slots.len(), 1);
}

/// A container that isn't part of a Compose project is its name: a replacement created under a random name and
/// renamed belongs to the name it ends up with, and the random name leaves nothing behind.
#[test]
fn plain_container_recreated_under_a_random_name() {
    let mut h = Host::new();
    h.create("c1", "db", None, "", "sha256:img1", "always");
    h.start("c1");
    h.take();
    h.stop("c1");
    h.destroy("c1");
    h.create("c2", "zealous_turing", None, "", "sha256:img2", "always");
    h.rename("c2", "db");
    h.start("c2");
    let kinds: Vec<Kind> = h.take().into_iter().map(|(k, _)| k).collect();
    assert_eq!(
        kinds,
        [
            Kind::Exited,
            Kind::Created,
            Kind::ImageUpdated,
            Kind::Started
        ]
    );
    assert_eq!(h.state.slots.len(), 1, "{:?}", h.state.by_key);
    let slot = h.slot("name:db");
    assert_eq!(slot.containers, ["c2"]);
    assert_eq!(slot.status, Status::Running);
}

#[test]
fn configuration_change_on_recreation() {
    let mut h = Host::new();
    h.create(
        "c1",
        "app",
        Some("site"),
        "app",
        "sha256:img1",
        "unless-stopped",
    );
    h.start("c1");
    h.take();
    // Created with another restart policy and environment.
    let mut inspect = h.docker["c1"].clone();
    inspect.id = "c2".into();
    inspect.name = "/c1aaaaaaaaaa_app".into();
    inspect.host_config.restart_policy.name = "always".into();
    inspect.config.env.push("LOG_LEVEL=debug".into());
    inspect.state.status = "created".into();
    h.docker.insert("c2".into(), inspect);
    h.send("c2", "create", &[]);
    let events = h.take_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, Kind::ConfigChanged);
    let paths: Vec<&str> = events[0].data["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, ["env.LOG_LEVEL", "restart"]);
}

#[test]
fn recreation_without_changes() {
    let mut h = Host::new();
    h.create(
        "c1",
        "app",
        Some("site"),
        "app",
        "sha256:img1",
        "unless-stopped",
    );
    h.start("c1");
    h.take();
    h.stop("c1");
    h.destroy("c1");
    h.create(
        "c2",
        "app",
        Some("site"),
        "app",
        "sha256:img1",
        "unless-stopped",
    );
    h.start("c2");
    let kinds: Vec<Kind> = h.take().into_iter().map(|(k, _)| k).collect();
    assert_eq!(kinds, [Kind::Exited, Kind::Recreated, Kind::Started]);
}

#[test]
fn restart_loop_and_recovery() {
    let mut h = Host::new();
    h.create(
        "c1",
        "app",
        Some("site"),
        "app",
        "sha256:img1",
        "unless-stopped",
    );
    h.start("c1");
    h.take();
    h.wait(MINUTE);
    h.crash("c1", 1);
    assert_eq!(
        h.take(),
        [
            (Kind::Exited, Severity::Critical),
            (Kind::Restarted, Severity::Warning)
        ]
    );
    h.wait(MINUTE);
    h.crash("c1", 1);
    h.wait(MINUTE);
    h.crash("c1", 1);
    let kinds: Vec<Kind> = h.take().into_iter().map(|(k, _)| k).collect();
    assert_eq!(
        kinds,
        [
            Kind::Exited,
            Kind::Restarted,
            Kind::Exited,
            Kind::Restarted,
            Kind::LoopStarted
        ]
    );
    assert_eq!(h.slot(APP).status, Status::Looping);
    // While it loops, each crash isn't news of its own.
    for _ in 0..20 {
        h.wait(10_000);
        h.crash("c1", 1);
    }
    assert_eq!(h.take(), []);
    assert_eq!(h.slot(APP).loop_restarts, 23);
    // Still looping a minute after the last restart.
    h.wait(MINUTE);
    h.tick();
    assert_eq!(h.take(), []);
    // Ten minutes without a restart: over.
    h.wait(10 * MINUTE);
    h.tick();
    let events = h.take_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, Kind::LoopEnded);
    assert_eq!(events[0].severity, Severity::Good);
    assert_eq!(h.slot(APP).status, Status::Running);
    assert_eq!(h.slot(APP).restarts.len(), 23);
    h.wait(DAY);
    h.tick();
    assert!(h.slot(APP).restarts.is_empty());
}

/// A loop goes on through a recreation: the new container crashing too is the same loop.
#[test]
fn restart_loop_survives_recreation() {
    let mut h = Host::new();
    h.create(
        "c1",
        "app",
        Some("site"),
        "app",
        "sha256:img1",
        "unless-stopped",
    );
    h.start("c1");
    for _ in 0..3 {
        h.wait(10_000);
        h.crash("c1", 1);
    }
    assert_eq!(h.slot(APP).status, Status::Looping);
    h.stop("c1");
    h.destroy("c1");
    h.create(
        "c2",
        "app",
        Some("site"),
        "app",
        "sha256:img2",
        "unless-stopped",
    );
    h.start("c2");
    h.take();
    assert_eq!(h.slot(APP).status, Status::Looping);
    h.wait(10_000);
    h.crash("c2", 1);
    assert_eq!(h.take(), []);
    assert_eq!(h.slot(APP).loop_restarts, 4);
}

#[test]
fn oom_kill() {
    let mut h = Host::new();
    h.create("c1", "app", Some("site"), "app", "sha256:img1", "no");
    h.with("c1", |i| {
        i.config
            .labels
            .insert("contmon.role".into(), "service".into());
    });
    h.start("c1");
    h.take();
    h.with("c1", |i| i.state.oom_killed = true);
    h.send("c1", "oom", &[]);
    h.die("c1", 137, false);
    let events = h.take_events();
    assert_eq!(
        events.iter().map(|e| e.kind).collect::<Vec<_>>(),
        [Kind::Oom, Kind::Exited]
    );
    assert!(events[1].message.starts_with("Killed: out of memory"));
    assert_eq!(h.slot(APP).status, Status::Failed);
}

#[test]
fn health_checks() {
    let mut h = Host::new();
    h.create(
        "c1",
        "app",
        Some("site"),
        "app",
        "sha256:img1",
        "unless-stopped",
    );
    h.start("c1");
    h.health("c1", "starting");
    assert_eq!(h.slot(APP).status, Status::Starting);
    h.health("c1", "healthy");
    assert_eq!(h.slot(APP).status, Status::Running);
    h.take();
    h.wait(MINUTE);
    h.health("c1", "unhealthy");
    h.health("c1", "unhealthy");
    let events = h.take_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].message, "Unhealthy: connection refused");
    assert_eq!(h.slot(APP).status, Status::Unhealthy);
    h.wait(5 * MINUTE);
    h.health("c1", "healthy");
    let events = h.take_events();
    assert_eq!(events[0].message, "Healthy again after 5m 0s");
    assert_eq!(events[0].severity, Severity::Good);
}

#[test]
fn oneshots() {
    let mut h = Host::new();
    h.create("c1", "init", Some("site"), "init", "sha256:img1", "no");
    h.start("c1");
    h.wait(3000);
    h.die("c1", 0, false);
    assert_eq!(h.slot("compose:site/init").role, Role::Oneshot);
    assert_eq!(h.slot("compose:site/init").status, Status::Completed);
    let events = h.take_events();
    assert_eq!(events.last().unwrap().message, "Completed after 3s");
    h.start("c1");
    h.die("c1", 2, false);
    assert_eq!(h.slot("compose:site/init").status, Status::Failed);
    assert_eq!(h.take().last(), Some(&(Kind::Exited, Severity::Critical)));
}

#[test]
fn an_exit_is_reported_once_whichever_sees_it_first() {
    let mut h = Host::new();
    h.create("c1", "backup", Some("site"), "backup", "sha256:img1", "no");
    h.start("c1");
    h.take();
    h.wait(4000);
    // It exits, and a comparison with Docker sees that before the die event is handled.
    let now = iso(h.now);
    h.with("c1", |i| {
        i.state.status = "exited".into();
        i.state.running = false;
        i.state.finished_at = now;
    });
    let all = h.docker.values().map(|i| (i.clone(), None)).collect();
    h.observe(Observation::Sync(all));
    h.send("c1", "die", &[("exitCode", "0")]);
    // One exit, not two.
    assert_eq!(h.take(), [(Kind::Exited, Severity::Good)]);
    assert_eq!(h.slot("compose:site/backup").status, Status::Completed);
    // The next run's exit is reported as usual.
    h.wait(HOUR);
    h.start("c1");
    h.wait(4000);
    h.die("c1", 0, false);
    assert_eq!(
        h.take(),
        [
            (Kind::Started, Severity::Info),
            (Kind::Exited, Severity::Good)
        ]
    );
    // The other way round: the die event first, then a comparison with what Docker records as the finish, a few
    // milliseconds before the event's time.
    h.wait(HOUR);
    h.start("c1");
    h.wait(4000);
    h.die("c1", 0, false);
    let finished = iso(h.now - 3);
    h.with("c1", |i| i.state.finished_at = finished);
    let all = h.docker.values().map(|i| (i.clone(), None)).collect();
    h.observe(Observation::Sync(all));
    assert_eq!(
        h.take(),
        [
            (Kind::Started, Severity::Info),
            (Kind::Exited, Severity::Good)
        ]
    );
}

#[test]
fn services_others_wait_for_are_oneshots() {
    let mut h = Host::new();
    h.create(
        "c1",
        "web",
        Some("site"),
        "web",
        "sha256:img1",
        "unless-stopped",
    );
    h.with("c1", |i| {
        i.config.labels.insert(
            "com.docker.compose.depends_on".into(),
            "migrate:service_completed_successfully:false".into(),
        );
    });
    // Learnt from the web container as a sync sees it after a restart of Contmon.
    h.state.containers.clear();
    let all = vec![(h.docker["c1"].clone(), None)];
    h.observe(Observation::Sync(all));
    h.create(
        "c2",
        "migrate",
        Some("site"),
        "migrate",
        "sha256:img1",
        "unless-stopped",
    );
    assert_eq!(h.slot("compose:site/migrate").role, Role::Oneshot);
    assert_eq!(h.slot("compose:site/web").role, Role::Service);
}

#[test]
fn stopped_service_and_removal() {
    let mut h = Host::new();
    h.create(
        "c1",
        "app",
        Some("site"),
        "app",
        "sha256:img1",
        "unless-stopped",
    );
    h.start("c1");
    h.take();
    h.stop("c1");
    assert_eq!(h.slot(APP).status, Status::Stopped);
    h.destroy("c1");
    assert_eq!(h.slot(APP).status, Status::Absent);
    h.wait(30_000);
    h.tick();
    assert_eq!(h.take().len(), 1);
    h.wait(MINUTE);
    h.tick();
    assert_eq!(h.take(), [(Kind::Removed, Severity::Warning)]);
    h.wait(MINUTE);
    h.tick();
    assert_eq!(h.take(), []);
}

/// A service that takes its time to stop after SIGTERM (a long stop timeout): still a stop, not a crash.
#[test]
fn slow_graceful_stop() {
    let mut h = Host::new();
    h.create(
        "c1",
        "db",
        Some("site"),
        "db",
        "sha256:img1",
        "unless-stopped",
    );
    h.with("c1", |i| i.config.stop_timeout = Some(300));
    // The snapshot was taken at creation: recreate it with the timeout.
    let image = h
        .state
        .images
        .get("sha256:img1")
        .map(|i| i.defaults.clone());
    let snapshot = Snapshot::new(&h.docker["c1"], image.as_ref());
    h.state.containers.get_mut("c1").unwrap().snapshot = snapshot;
    h.start("c1");
    h.take();
    h.send("c1", "kill", &[("signal", "15")]);
    h.wait(4 * MINUTE);
    h.die("c1", 0, false);
    h.send("c1", "stop", &[]);
    let events = h.take_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].severity, Severity::Info, "{}", events[0].message);
    assert!(events[0].message.starts_with("Stopped (SIGTERM)"));
    assert_eq!(h.slot("compose:site/db").status, Status::Stopped);
}

/// Past the stop timeout a die isn't the stop's: a SIGTERM the process ignored, then a crash much later.
#[test]
fn crash_long_after_a_signal() {
    let mut h = Host::new();
    h.create(
        "c1",
        "app",
        Some("site"),
        "app",
        "sha256:img1",
        "unless-stopped",
    );
    h.start("c1");
    h.take();
    h.send("c1", "kill", &[("signal", "15")]);
    h.wait(HOUR);
    h.die("c1", 1, false);
    assert_eq!(h.take(), [(Kind::Exited, Severity::Critical)]);
}

/// A reload signal isn't a stop: a crash right after it is a crash.
#[test]
fn crash_after_a_reload_signal() {
    let mut h = Host::new();
    h.create(
        "c1",
        "app",
        Some("site"),
        "app",
        "sha256:img1",
        "unless-stopped",
    );
    h.start("c1");
    h.take();
    h.send("c1", "kill", &[("signal", "1")]);
    h.wait(5000);
    h.die("c1", 1, false);
    assert_eq!(h.take(), [(Kind::Exited, Severity::Critical)]);
    assert_eq!(h.slot(APP).status, Status::Failed);
}

/// A container configured to stop with another signal (httpd: SIGWINCH) is stopped by it.
#[test]
fn custom_stop_signal() {
    let mut h = Host::new();
    h.create(
        "c1",
        "web",
        Some("site"),
        "web",
        "sha256:img1",
        "unless-stopped",
    );
    h.state
        .containers
        .get_mut("c1")
        .unwrap()
        .snapshot
        .stop_signal = "SIGWINCH".into();
    h.start("c1");
    h.take();
    h.send("c1", "kill", &[("signal", "28")]);
    h.die("c1", 0, false);
    assert_eq!(h.take(), [(Kind::Exited, Severity::Info)]);
}

/// The stop reported before the die, its signal too long ago to tell: the stop says it was asked for.
#[test]
fn stop_without_a_recent_signal() {
    let mut h = Host::new();
    h.create(
        "c1",
        "app",
        Some("site"),
        "app",
        "sha256:img1",
        "unless-stopped",
    );
    h.start("c1");
    h.take();
    h.send("c1", "kill", &[("signal", "15")]);
    h.wait(HOUR);
    let now = iso(h.now);
    h.with("c1", |i| {
        i.state.status = "exited".into();
        i.state.running = false;
        i.state.exit_code = 0;
        i.state.finished_at = now;
    });
    h.send("c1", "stop", &[]);
    h.send("c1", "die", &[("exitCode", "0")]);
    let events = h.take_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].severity, Severity::Info);
    assert_eq!(events[0].message, "Stopped, exit code 0");
}

/// Docker reported the OOM kill as an event but the inspect after the die doesn't say so.
#[test]
fn oom_event_without_the_flag() {
    let mut h = Host::new();
    h.create(
        "c1",
        "app",
        Some("site"),
        "app",
        "sha256:img1",
        "unless-stopped",
    );
    h.start("c1");
    h.take();
    h.send("c1", "oom", &[]);
    h.die("c1", 137, true);
    let events = h.take_events();
    assert!(
        events[1].message.starts_with("Killed: out of memory"),
        "{}",
        events[1].message
    );
    // A new run starts without it.
    h.wait(1000);
    h.with("c1", |i| i.restart_count += 1);
    h.start("c1");
    assert!(!h.state.containers["c1"].oom_killed);
}

/// Docker may report the stop before the die: the container is stopped all along, never failed.
#[test]
fn stop_reported_before_die() {
    let mut h = Host::new();
    h.create(
        "c1",
        "app",
        Some("site"),
        "app",
        "sha256:img1",
        "unless-stopped",
    );
    h.start("c1");
    h.send("c1", "kill", &[("signal", "15")]);
    let now = iso(h.now);
    h.with("c1", |i| {
        i.state.status = "exited".into();
        i.state.running = false;
        i.state.exit_code = 137;
        i.state.finished_at = now;
    });
    h.send("c1", "stop", &[]);
    h.send("c1", "die", &[("exitCode", "137")]);
    let spans: Vec<Status> = h
        .effects
        .iter()
        .filter_map(|e| match e {
            Effect::Span { status, .. } => Some(*status),
            _ => None,
        })
        .collect();
    assert_eq!(spans.last(), Some(&Status::Stopped));
    assert!(!spans.contains(&Status::Failed), "{spans:?}");
}

#[test]
fn renaming_a_running_container() {
    let mut h = Host::new();
    h.create(
        "c1",
        "app",
        Some("site"),
        "app",
        "sha256:img1",
        "unless-stopped",
    );
    h.start("c1");
    h.take();
    h.rename("c1", "app2");
    assert_eq!(h.take(), [(Kind::Renamed, Severity::Info)]);
    assert_eq!(h.slot(APP).name, "app2");
}

#[test]
fn sync_finds_what_happened_unobserved() {
    let mut h = Host::new();
    h.create(
        "c1",
        "app",
        Some("site"),
        "app",
        "sha256:img1",
        "unless-stopped",
    );
    h.start("c1");
    h.create(
        "c2",
        "gone",
        Some("site"),
        "gone",
        "sha256:img1",
        "unless-stopped",
    );
    h.start("c2");
    h.take();
    // Unobserved: c1 restarted twice and is unhealthy, c2 was removed, c3 appeared.
    h.wait(HOUR);
    let started = iso(h.now - MINUTE);
    h.with("c1", |i| {
        i.restart_count = 2;
        i.state.started_at = started;
        i.state.health = Some(DockerHealth {
            status: "unhealthy".into(),
            ..Default::default()
        });
    });
    h.docker.remove("c2");
    let mut c3 = h.docker["c1"].clone();
    c3.id = "c3".into();
    c3.name = "/new".into();
    c3.config.labels = labels(Some("site"), "new");
    h.docker.insert("c3".into(), c3);
    let all = h
        .docker
        .values()
        .map(|i| (i.clone(), Some(Host::image(&i.image, "1"))))
        .collect();
    h.observe(Observation::Sync(all));
    let events = h.take_events();
    let kinds: Vec<(Kind, bool)> = events
        .iter()
        .map(|e| (e.kind, e.data.get("missed").is_some()))
        .collect();
    assert_eq!(
        kinds,
        [
            (Kind::Restarted, true),
            (Kind::Health, true),
            (Kind::Created, true)
        ]
    );
    assert_eq!(events[0].data["count"], 2);
    assert_eq!(h.slot(APP).status, Status::Unhealthy);
    assert_eq!(h.slot("compose:site/gone").status, Status::Absent);
    // A second sync finds nothing new.
    let all = h.docker.values().map(|i| (i.clone(), None)).collect();
    h.observe(Observation::Sync(all));
    assert_eq!(h.take(), []);
}

#[test]
fn status_kept_across_a_time_not_watched() {
    let mut h = Host::new();
    for (id, service) in [("c1", "app"), ("c2", "worker"), ("c3", "old")] {
        h.create(id, service, Some("site"), service, "sha256:img1", "always");
        h.start(id);
    }
    let started = h.now;
    h.wait(HOUR);
    h.stop("c3");
    h.destroy("c3");
    let removed = h.now;
    h.wait(DAY);
    // Contmon stops for ten minutes; meanwhile the worker crashes and Docker restarts it.
    let gap = h.now;
    let fx = h.state.unknown_since(gap);
    h.record(&fx);
    h.effects.extend(fx);
    assert_eq!(h.slot(APP).status, Status::Unknown);
    h.wait(5 * MINUTE);
    let restarted = iso(h.now);
    h.with("c2", |i| {
        i.restart_count = 1;
        i.state.started_at = restarted;
    });
    h.wait(5 * MINUTE);
    let all = h
        .docker
        .values()
        .map(|i| (i.clone(), Some(Host::image(&i.image, "1"))))
        .collect();
    h.observe(Observation::Sync(all));
    // The app has been running since it started, as before; the time not watched stays on the timeline.
    assert_eq!(h.slot(APP).status, Status::Running);
    assert_eq!(h.slot(APP).status_since, started);
    assert!(
        h.effects
            .iter()
            .any(|e| matches!(e, Effect::Span { status: Status::Running, at, .. } if *at == h.now))
    );
    // The worker since it was found again: when it restarted isn't known to more than that.
    let worker = h.slot("compose:site/worker");
    assert_eq!(worker.status, Status::Running);
    assert_eq!(worker.status_since, h.now);
    assert_eq!(worker.before_unknown, None);
    // Removed before, removed since then.
    let old = h.slot("compose:site/old");
    assert_eq!(old.status, Status::Absent);
    assert_eq!(old.status_since, removed);
}

#[test]
fn update_available() {
    let mut h = Host::new();
    h.create(
        "c1",
        "app",
        Some("site"),
        "app",
        "sha256:img1",
        "unless-stopped",
    );
    h.start("c1");
    let slot = h.state.by_key[APP];
    h.observe(Observation::Newest {
        slot,
        image: Some(Host::image("sha256:img1", "1")),
    });
    assert!(h.slot(APP).update_available.is_none());
    h.observe(Observation::Newest {
        slot,
        image: Some(Host::image("sha256:img2", "2")),
    });
    let available = h.slot(APP).update_available.clone().unwrap();
    assert_eq!(available.id, "sha256:img2");
    assert_eq!(available.version.as_deref(), Some("2"));
    // Recreated with it: no longer pending.
    h.stop("c1");
    h.destroy("c1");
    h.create(
        "c2",
        "app",
        Some("site"),
        "app",
        "sha256:img2",
        "unless-stopped",
    );
    assert!(h.slot(APP).update_available.is_none());
}

#[test]
fn image_references() {
    assert_eq!(split_ref("nginx:latest"), ("nginx", Some("latest"), None));
    assert_eq!(
        split_ref("localhost:5000/app"),
        ("localhost:5000/app", None, None)
    );
    assert_eq!(
        split_ref("localhost:5000/app:2@sha256:ab"),
        ("localhost:5000/app", Some("2"), Some("sha256:ab"))
    );
    let image = ImageInfo {
        digests: vec![
            "mirror.example/nginx@sha256:other".into(),
            "nginx@sha256:abc".into(),
        ],
        ..ImageInfo::default()
    };
    let r = ImageRef::new("docker.io/library/nginx:3", "sha256:id", Some(&image));
    assert_eq!(r.digest.as_deref(), Some("sha256:abc"));
    assert_eq!(r.pin, "docker.io/library/nginx@sha256:abc");
    let local = ImageRef::new("app:dev", "sha256:id", Some(&ImageInfo::default()));
    assert_eq!(local.pin, "sha256:id");
}

/// Processes of one container killed for memory again and again (a browser's tabs): an event an hour, counting.
#[test]
fn repeated_oom_kills_fold() {
    let mut h = Host::new();
    h.create(
        "c1",
        "browser",
        Some("site"),
        "browser",
        "sha256:img1",
        "unless-stopped",
    );
    h.start("c1");
    h.take();
    for _ in 0..30 {
        h.send("c1", "oom", &[]);
        h.wait(5 * MINUTE);
    }
    let events = h.take_events();
    assert_eq!(events.len(), 3, "{events:?}");
    assert!(
        events[1].message.ends_with("and 11 more before"),
        "{}",
        events[1].message
    );
    assert_eq!(events[1].data["more"], 11);
}

/// One-off runs (`docker run --rm`, or a container removed within minutes): a completed run, archived once gone,
/// its removal no warning. A Compose service or a plain container that lived is still reported.
#[test]
fn throwaway_containers() {
    let mut h = Host::new();
    h.create("c1", "amazing_hodgkin", None, "", "sha256:img1", "no");
    h.with("c1", |i| i.host_config.auto_remove = true);
    // The role and the snapshot come from the creation: as if created with --rm.
    let image = h
        .state
        .images
        .get("sha256:img1")
        .map(|i| i.defaults.clone());
    let snapshot = Snapshot::new(&h.docker["c1"], image.as_ref());
    h.state.containers.get_mut("c1").unwrap().snapshot = snapshot;
    h.start("c1");
    h.wait(2000);
    h.die("c1", 0, false);
    h.destroy("c1");
    h.wait(2 * MINUTE);
    h.tick();
    let events = h.take_events();
    assert_eq!(
        events.last().map(|e| (e.kind, e.severity)),
        Some((Kind::Removed, Severity::Info))
    );
    assert!(
        h.slot("name:amazing_hodgkin")
            .archived(h.now, &h.state.settings)
    );

    // A plain container that ran for a day: its removal is news, and it stays shown a while.
    h.create("c2", "db", None, "", "sha256:img1", "always");
    h.start("c2");
    h.wait(DAY);
    h.stop("c2");
    h.destroy("c2");
    h.wait(2 * MINUTE);
    h.tick();
    let events = h.take_events();
    assert_eq!(
        events.last().map(|e| (e.kind, e.severity)),
        Some((Kind::Removed, Severity::Warning))
    );
    assert!(!h.slot("name:db").archived(h.now, &h.state.settings));

    // A Compose service removed right away isn't a throwaway.
    h.create(
        "c3",
        "web",
        Some("site"),
        "web",
        "sha256:img1",
        "unless-stopped",
    );
    h.destroy("c3");
    h.wait(2 * MINUTE);
    assert!(
        !h.slot("compose:site/web")
            .archived(h.now, &h.state.settings)
    );
}

/// A removal acknowledged in the UI archives the tracked container at once; a new container shows it again.
#[test]
fn acknowledged_removal() {
    let mut h = Host::new();
    h.create("c1", "db", None, "", "sha256:img1", "always");
    h.start("c1");
    h.wait(DAY);
    // Not while it has a container.
    let slot = h.slot("name:db").id;
    assert!(h.state.dismiss(slot).is_none());
    assert!(h.state.dismiss(slot + 100).is_none());

    h.stop("c1");
    h.destroy("c1");
    h.wait(10_000);
    assert!(!h.slot("name:db").archived(h.now, &h.state.settings));
    assert_eq!(h.state.dismiss(slot), Some(vec![Effect::SaveSlot(slot)]));
    assert!(h.slot("name:db").archived(h.now, &h.state.settings));
    // Its removal is still recorded, no longer as a warning.
    h.wait(2 * MINUTE);
    h.tick();
    let events = h.take_events();
    assert_eq!(
        events.last().map(|e| (e.kind, e.severity)),
        Some((Kind::Removed, Severity::Info))
    );

    h.create("c2", "db", None, "", "sha256:img1", "always");
    assert!(!h.slot("name:db").archived(h.now, &h.state.settings));
    h.destroy("c2");
    h.wait(10_000);
    assert!(!h.slot("name:db").archived(h.now, &h.state.settings));
}

#[test]
fn starting_too_long() {
    let mut h = Host::new();
    h.create(
        "c1",
        "app",
        Some("site"),
        "app",
        "sha256:img1",
        "unless-stopped",
    );
    h.start("c1");
    h.health("c1", "starting");
    h.take();
    h.wait(4 * MINUTE);
    h.tick();
    assert_eq!(h.take(), []);
    h.wait(2 * MINUTE);
    h.tick();
    let events = h.take_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, Kind::Health);
    assert_eq!(events[0].severity, Severity::Warning);
    assert_eq!(events[0].message, "Health check not passed after 6m 0s");
    assert_eq!(events[0].data["status"], "starting");
    assert_eq!(events[0].container.as_deref(), Some("c1"));
    // Once per start.
    h.wait(10 * MINUTE);
    h.tick();
    assert_eq!(h.take(), []);
    h.health("c1", "healthy");
    assert_eq!(h.take(), [(Kind::Health, Severity::Info)]);
    // A new start that takes too long is reported again.
    h.stop("c1");
    h.start("c1");
    h.health("c1", "starting");
    h.take();
    h.wait(6 * MINUTE);
    h.tick();
    assert_eq!(h.take(), [(Kind::Health, Severity::Warning)]);
}

/// What was known when Contmon stopped isn't news when it starts again: the first comparison derives no event of
/// it, so no alert is sent again. What happened while it was stopped is.
#[test]
fn no_alert_again_after_a_restart() {
    use crate::notify::Alert;
    let mut h = Host::new();
    // A failing health check, a failed one-shot, a restart loop, a start that takes too long, an OOM kill.
    for (id, name, restart) in [
        ("c1", "web", "always"),
        ("c2", "migrate", "no"),
        ("c3", "worker", "always"),
        ("c4", "slow", "always"),
        ("c5", "cache", "always"),
        ("c6", "api", "always"),
    ] {
        h.create(id, name, Some("site"), name, "sha256:img1", restart);
        h.start(id);
    }
    h.wait(MINUTE);
    h.health("c1", "unhealthy");
    h.die("c2", 1, false);
    for _ in 0..3 {
        h.wait(10_000);
        h.crash("c3", 1);
    }
    h.health("c4", "starting");
    h.with("c5", |i| i.state.oom_killed = true);
    h.send("c5", "oom", &[]);
    h.die("c5", 137, false);
    h.wait(6 * MINUTE);
    h.tick();
    let mut alerts = h.take_alerts();
    alerts.sort();
    assert_eq!(
        alerts,
        [
            // The one-shot, and the worker's three crashes (the limiter holds back the second and the third).
            Alert::Crash,
            Alert::Crash,
            Alert::Crash,
            Alert::Crash,
            Alert::Oom,
            Alert::Oom,
            Alert::Loop,
            Alert::Unhealthy,
            Alert::Starting
        ]
    );
    assert_eq!(h.slot("compose:site/worker").status, Status::Looping);

    // Stopped for a while, nothing changed: nothing to tell.
    h.restart(2 * MINUTE);
    h.sync();
    h.tick();
    assert_eq!(h.take_alerts(), []);
    assert_eq!(h.slot("compose:site/web").status, Status::Unhealthy);
    assert_eq!(h.slot("compose:site/slow").status, Status::Starting);
    assert_eq!(h.slot("compose:site/worker").status, Status::Looping);
    // A second comparison neither.
    h.sync();
    assert_eq!(h.take_alerts(), []);

    // Stopped again; meanwhile the API crashed, the one-shot ran and failed once more, and the worker's loop
    // ended.
    h.wait(MINUTE);
    let stopped = h.now;
    h.restart(0);
    h.wait(MINUTE);
    let now = iso(h.now);
    h.with("c6", |i| {
        i.state.status = "exited".into();
        i.state.running = false;
        i.state.exit_code = 2;
        i.state.finished_at = now.clone();
    });
    h.with("c2", |i| {
        i.state.started_at = iso(stopped + 1000);
        i.state.finished_at = now;
        i.state.exit_code = 1;
    });
    h.wait(MINUTE);
    h.sync();
    h.tick();
    let events = h.take_events();
    let alerts: Vec<(Alert, bool)> = events
        .iter()
        .filter_map(|e| {
            crate::notify::classify(e.kind, e.severity, &e.data)
                .map(|a| (a, e.data["missed"] == true))
        })
        .collect();
    assert_eq!(
        alerts,
        [
            (Alert::Crash, true),
            (Alert::Crash, true),
            (Alert::LoopEnded, false)
        ]
    );
}

/// Compose recreates a container in the same run as Contmon: the new one is created just before Contmon stops, so
/// Contmon first finds it after its restart, already running. Its creation is older than the time not watched: the
/// timeline must still end that time when Contmon finds it, not stay "unknown" until the next restart.
#[test]
fn recreated_just_before_contmon_stops() {
    let mut h = Host::new();
    h.create(
        "old000000000aaaa",
        "app",
        Some("site"),
        "app",
        "sha256:img1",
        "unless-stopped",
    );
    h.start("old000000000aaaa");
    h.wait(HOUR);
    // Compose creates the replacement; Contmon stops 65 ms later without seeing it.
    h.create_unseen("new000000000bbbb", "app", Some("site"), "app");
    h.wait(65);
    let stopped = h.now;
    h.restart(18_000);
    assert_eq!(h.shown(APP), Some(Status::Unknown));
    // Meanwhile the old one went and the new one started.
    h.docker.remove("old000000000aaaa");
    let started = iso(h.now - 3_000);
    h.with("new000000000bbbb", |i| {
        i.state.status = "running".into();
        i.state.running = true;
        i.state.started_at = started;
    });
    h.sync();
    assert_eq!(h.slot(APP).status, Status::Running);
    assert_eq!(h.shown(APP), Some(Status::Running));
    // The time not watched stays on the timeline, from when Contmon stopped until it found the container.
    let id = h.state.by_key[APP];
    assert_eq!(h.spans.get(&(id, stopped)), Some(&Status::Unknown));
    let (&(_, back), _) = h
        .spans
        .range((id, stopped + 1)..=(id, i64::MAX))
        .next()
        .unwrap();
    assert_eq!(back, h.now);
    // Later events don't need to repair it.
    h.wait(MINUTE);
    h.stop("new000000000bbbb");
    assert_eq!(h.shown(APP), Some(Status::Stopped));
}

/// The same race when Contmon saw the creation, but not the start: found running after the restart.
#[test]
fn created_before_contmon_stops_started_while_it_doesnt_watch() {
    let mut h = Host::new();
    h.create(
        "old000000000aaaa",
        "app",
        Some("site"),
        "app",
        "sha256:img1",
        "unless-stopped",
    );
    h.start("old000000000aaaa");
    h.wait(HOUR);
    h.create(
        "new000000000bbbb",
        "app",
        Some("site"),
        "app",
        "sha256:img1",
        "unless-stopped",
    );
    h.wait(65);
    h.restart(18_000);
    h.docker.remove("old000000000aaaa");
    let started = iso(h.now - 3_000);
    h.with("new000000000bbbb", |i| {
        i.state.status = "running".into();
        i.state.running = true;
        i.state.started_at = started;
    });
    h.sync();
    assert_eq!(h.slot(APP).status, Status::Running);
    assert_eq!(h.shown(APP), Some(Status::Running));
}

/// A one-shot recreated and completed just before Contmon stops, found completed after its restart.
#[test]
fn oneshot_completed_just_before_contmon_stops() {
    let mut h = Host::new();
    h.create(
        "old000000000aaaa",
        "init",
        Some("site"),
        "init",
        "sha256:img1",
        "no",
    );
    h.start("old000000000aaaa");
    h.wait(1000);
    h.die("old000000000aaaa", 0, false);
    h.wait(HOUR);
    h.docker.remove("old000000000aaaa");
    h.create_unseen("new000000000bbbb", "init", Some("site"), "init");
    let finished = iso(h.now + 50);
    let started = iso(h.now + 10);
    h.with("new000000000bbbb", |i| {
        i.host_config.restart_policy.name = "no".into();
        i.state.status = "exited".into();
        i.state.started_at = started;
        i.state.finished_at = finished;
    });
    h.wait(65);
    h.restart(18_000);
    h.sync();
    assert_eq!(
        h.shown("compose:site/init"),
        Some(h.slot("compose:site/init").status)
    );
    assert_ne!(h.shown("compose:site/init"), Some(Status::Unknown));
}
