//! Which tracked container a Docker container is, and what kind.
//!
//! Containers come and go under one name: Docker Compose recreates a container by creating the new one under a
//! temporary name (`<old id>_<name>`), removing the old one and renaming the new one; image updaters create the new
//! one under a random name, then rename it, or rename the old one away first. Docker's ids change every time, and for
//! a moment two containers may claim a name, or none. Compose's labels don't change: a container of a Compose project
//! is its project and service (and replica number). Any other container is its name.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[cfg(test)]
use ts_rs::TS;

pub const PROJECT: &str = "com.docker.compose.project";
pub const SERVICE: &str = "com.docker.compose.service";
const NUMBER: &str = "com.docker.compose.container-number";
const ONEOFF: &str = "com.docker.compose.oneoff";
const DEPENDS_ON: &str = "com.docker.compose.depends_on";

/// `contmon.role`: `service` or `oneshot`, when the guess is wrong.
pub const ROLE_LABEL: &str = "contmon.role";
/// `contmon.ignore=true`: not tracked at all.
pub const IGNORE_LABEL: &str = "contmon.ignore";
/// What healthmon, contmon's predecessor, read: `healthmon.role=task` is a one-shot.
const LEGACY_ROLE_LABEL: &str = "healthmon.role";

/// Services run all the time; one-shots run to completion (migrations, setup jobs) and are fine once they exited
/// successfully.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "model.ts"))]
#[serde(rename_all = "camelCase")]
pub enum Role {
    Service,
    Oneshot,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    /// Stable across recreations: `compose:<project>/<service>`, or `name:<name>`.
    pub key: String,
    pub project: Option<String>,
    pub service: Option<String>,
}

pub fn ignored(labels: &BTreeMap<String, String>) -> bool {
    labels
        .get(IGNORE_LABEL)
        .is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "true" | "1" | "yes"))
}

/// The identity of a container with these labels and this name (without the leading slash).
pub fn identify(labels: &BTreeMap<String, String>, name: &str) -> Identity {
    let name = name.trim_start_matches('/');
    match (labels.get(PROJECT), labels.get(SERVICE)) {
        (Some(project), Some(service)) if !project.is_empty() && !service.is_empty() => {
            let mut key = format!("compose:{project}/{service}");
            if labels
                .get(ONEOFF)
                .is_some_and(|v| v.eq_ignore_ascii_case("true"))
            {
                // `docker compose run`: each run is a container of its own, all of them one-off runs of the service.
                key.push_str(":run");
            } else if let Some(number) = labels.get(NUMBER).filter(|n| n.as_str() != "1") {
                key.push('#');
                key.push_str(number);
            }
            Identity {
                key,
                project: Some(project.clone()),
                service: Some(service.clone()),
            }
        }
        _ => Identity {
            key: format!("name:{name}"),
            project: None,
            service: None,
        },
    }
}

/// Whether a container is a one-shot: as its labels say, or else as its restart policy suggests (a container that
/// is never restarted runs to completion). A Compose one-off run (`docker compose run`) is one too.
pub fn role(labels: &BTreeMap<String, String>, restart_policy: &str) -> Role {
    if let Some(role) = labels.get(ROLE_LABEL) {
        return match role.as_str() {
            "oneshot" | "one-shot" | "task" | "job" => Role::Oneshot,
            _ => Role::Service,
        };
    }
    if let Some(role) = labels.get(LEGACY_ROLE_LABEL) {
        return if role == "task" {
            Role::Oneshot
        } else {
            Role::Service
        };
    }
    if labels
        .get(ONEOFF)
        .is_some_and(|v| v.eq_ignore_ascii_case("true"))
    {
        return Role::Oneshot;
    }
    match restart_policy {
        "" | "no" => Role::Oneshot,
        _ => Role::Service,
    }
}

/// Compose's `depends_on` label: `service:condition:restart,...`. Services other services wait to complete
/// (`service_completed_successfully`) are one-shots.
pub fn completed_dependencies(labels: &BTreeMap<String, String>) -> Vec<String> {
    labels.get(DEPENDS_ON).map_or_default(|v| {
        v.split(',')
            .filter_map(|d| {
                let mut parts = d.split(':');
                let service = parts.next()?;
                (parts.next() == Some("service_completed_successfully")).then(|| service.to_owned())
            })
            .collect()
    })
}

/// Whether a name is one a container has only for a moment while it replaces another: Compose's
/// `<12 hex digits>_<name>`.
pub fn is_transient_name(name: &str) -> bool {
    name.split_once('_').is_some_and(|(prefix, rest)| {
        prefix.len() == 12 && prefix.bytes().all(|b| b.is_ascii_hexdigit()) && !rest.is_empty()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn compose_containers_are_their_service() {
        let l = labels(&[(PROJECT, "apps"), (SERVICE, "api"), (NUMBER, "1")]);
        assert_eq!(identify(&l, "/api").key, "compose:apps/api");
        // Under a temporary or random name, mid-recreation: the same.
        assert_eq!(identify(&l, "4c2e9d1a7b3f_api").key, "compose:apps/api");
        assert_eq!(identify(&l, "vibrant_lovelace").key, "compose:apps/api");
        let second = labels(&[(PROJECT, "apps"), (SERVICE, "worker"), (NUMBER, "2")]);
        assert_eq!(identify(&second, "x").key, "compose:apps/worker#2");
        let run = labels(&[(PROJECT, "apps"), (SERVICE, "tool"), (ONEOFF, "True")]);
        assert_eq!(identify(&run, "x").key, "compose:apps/tool:run");
        assert_eq!(identify(&labels(&[]), "/plain").key, "name:plain");
    }

    #[test]
    fn roles() {
        assert_eq!(role(&labels(&[]), "unless-stopped"), Role::Service);
        assert_eq!(role(&labels(&[]), "no"), Role::Oneshot);
        assert_eq!(
            role(&labels(&[(ROLE_LABEL, "oneshot")]), "always"),
            Role::Oneshot
        );
        assert_eq!(
            role(&labels(&[(ROLE_LABEL, "service")]), "no"),
            Role::Service
        );
        assert_eq!(
            role(&labels(&[(LEGACY_ROLE_LABEL, "task")]), "always"),
            Role::Oneshot
        );
    }

    #[test]
    fn dependencies() {
        let l = labels(&[(
            DEPENDS_ON,
            "migrate:service_completed_successfully:false,db:service_healthy:true",
        )]);
        assert_eq!(completed_dependencies(&l), ["migrate"]);
    }

    #[test]
    fn transient_names() {
        assert!(is_transient_name("4c2e9d1a7b3f_blog"));
        assert!(!is_transient_name("init_db"));
        assert!(!is_transient_name("blog"));
    }
}
