//! How well a container is configured: whether it runs as root, can write its filesystem, keeps capabilities, is
//! limited, mounts the Docker socket, ... Each check passes, warns or fails, and the weighted results make a grade.

use serde::{Deserialize, Serialize};

#[cfg(test)]
use ts_rs::TS;

use crate::identity::Role;
use crate::model::Snapshot;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "model.ts"))]
#[serde(rename_all = "camelCase")]
pub enum Verdict {
    Pass,
    /// Worth knowing, not scored: e.g. a published port.
    Info,
    Warn,
    Fail,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "model.ts"))]
#[serde(rename_all = "camelCase")]
pub struct Check {
    /// Stable id: `user`, `readOnly`, ...
    pub id: String,
    pub title: String,
    pub verdict: Verdict,
    /// What was found.
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "model.ts"))]
#[serde(rename_all = "camelCase")]
pub struct Audit {
    /// A (best) to F.
    pub grade: String,
    /// 0..=100.
    pub score: i64,
    pub checks: Vec<Check>,
}

/// Capabilities that make a container's root (nearly) the host's root.
const DANGEROUS_CAPS: &[&str] = &[
    "ALL",
    "SYS_ADMIN",
    "SYS_MODULE",
    "SYS_PTRACE",
    "SYS_RAWIO",
    "SYS_BOOT",
    "DAC_READ_SEARCH",
    "BPF",
    "PERFMON",
    "NET_ADMIN",
    "MAC_ADMIN",
];

/// Host paths a writable bind mount of gives the container the host.
const SENSITIVE_PATHS: &[&str] = &[
    "/",
    "/etc",
    "/root",
    "/home",
    "/proc",
    "/sys",
    "/dev",
    "/boot",
    "/usr",
    "/var/run",
    "/run",
    "/var/lib/docker",
];

/// A path without its trailing slashes, `/` staying `/`.
fn normalize_path(path: &str) -> &str {
    match path.trim_end_matches('/') {
        "" => "/",
        trimmed => trimmed,
    }
}

fn cap_name(cap: &str) -> String {
    cap.trim_start_matches("CAP_").to_ascii_uppercase()
}

fn is_root(user: &str) -> bool {
    let name = user.split(':').next().unwrap_or("");
    name.is_empty() || name == "root" || name == "0"
}

fn bytes(n: i64) -> String {
    const MIB: i64 = 1024 * 1024;
    if n >= 1024 * MIB && n % (1024 * MIB) == 0 {
        format!("{} GiB", n / (1024 * MIB))
    } else {
        format!("{} MiB", n / MIB)
    }
}

/// The checks that weigh, and how much.
fn weight(id: &str) -> i64 {
    match id {
        "privileged" | "dockerSocket" => 4,
        "user" | "capabilities" | "noNewPrivileges" | "readOnly" => 3,
        "memory" | "confinement" | "namespaces" | "mounts" => 2,
        _ => 1,
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "one check after another, each a few lines"
)]
pub fn audit(snapshot: &Snapshot, role: Role) -> Audit {
    let mut checks = Vec::new();
    let mut check = |id: &str, title: &str, verdict: Verdict, detail: String| {
        checks.push(Check {
            id: id.to_owned(),
            title: title.to_owned(),
            verdict,
            detail,
        });
    };

    check(
        "privileged",
        "Not privileged",
        if snapshot.privileged {
            Verdict::Fail
        } else {
            Verdict::Pass
        },
        if snapshot.privileged {
            "Runs privileged: every capability and device of the host".into()
        } else {
            "Not privileged".into()
        },
    );

    let root = is_root(&snapshot.user);
    check(
        "user",
        "Runs as a non-root user",
        if root { Verdict::Warn } else { Verdict::Pass },
        if snapshot.user.is_empty() {
            "No user set: root".into()
        } else {
            format!("Runs as {}", snapshot.user)
        },
    );

    check(
        "readOnly",
        "Read-only root filesystem",
        if snapshot.read_only {
            Verdict::Pass
        } else {
            Verdict::Warn
        },
        if snapshot.read_only {
            "The image's filesystem is read-only".into()
        } else {
            "The container can write to its image's filesystem".into()
        },
    );

    let dropped_all = snapshot.cap_drop.iter().any(|c| cap_name(c) == "ALL");
    let added: Vec<String> = snapshot.cap_add.iter().map(|c| cap_name(c)).collect();
    let dangerous: Vec<&String> = added
        .iter()
        .filter(|c| DANGEROUS_CAPS.contains(&c.as_str()))
        .collect();
    let (verdict, detail) = if snapshot.privileged {
        (Verdict::Fail, "All of them (privileged)".to_owned())
    } else if !dangerous.is_empty() {
        (
            Verdict::Fail,
            format!(
                "Adds {}",
                dangerous
                    .iter()
                    .map(|c| c.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        )
    } else if dropped_all {
        if added.is_empty() {
            (Verdict::Pass, "Drops all".to_owned())
        } else {
            (
                Verdict::Pass,
                format!("Drops all, adds {}", added.join(", ")),
            )
        }
    } else if added.is_empty() {
        (
            Verdict::Warn,
            "Keeps Docker's default capabilities (CHOWN, DAC_OVERRIDE, SETUID, NET_RAW, ...)"
                .to_owned(),
        )
    } else {
        (
            Verdict::Warn,
            format!("Keeps Docker's defaults and adds {}", added.join(", ")),
        )
    };
    check("capabilities", "Capabilities dropped", verdict, detail);

    let nnp = snapshot.security_opt.iter().any(|o| {
        let o = o.replace('=', ":");
        o == "no-new-privileges" || o == "no-new-privileges:true"
    });
    check(
        "noNewPrivileges",
        "No new privileges",
        if nnp { Verdict::Pass } else { Verdict::Warn },
        if nnp {
            "setuid binaries can't gain privileges".into()
        } else {
            "Not set: setuid binaries can gain privileges".into()
        },
    );

    let unconfined: Vec<&String> = snapshot
        .security_opt
        .iter()
        .filter(|o| o.ends_with("unconfined"))
        .collect();
    check(
        "confinement",
        "Seccomp and AppArmor",
        if unconfined.is_empty() {
            Verdict::Pass
        } else {
            Verdict::Fail
        },
        if unconfined.is_empty() {
            "Docker's default profiles".into()
        } else {
            unconfined
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        },
    );

    let socket: Vec<&String> = snapshot
        .mounts
        .iter()
        .filter(|(dest, m)| {
            m.kind == "bind" && (m.source.ends_with("docker.sock") || dest.ends_with("docker.sock"))
        })
        .map(|(dest, _)| dest)
        .collect();
    check(
        "dockerSocket",
        "No Docker socket",
        if socket.is_empty() {
            Verdict::Pass
        } else {
            Verdict::Fail
        },
        if socket.is_empty() {
            "The Docker socket isn't mounted".into()
        } else {
            "The Docker socket is mounted: control of the host".into()
        },
    );

    let shared: Vec<String> = [
        ("network", &snapshot.network_mode),
        ("pid", &snapshot.pid_mode),
        ("ipc", &snapshot.ipc_mode),
        ("userns", &snapshot.userns_mode),
    ]
    .iter()
    .filter(|(_, mode)| mode.as_str() == "host")
    .map(|(name, _)| (*name).to_owned())
    .collect();
    check(
        "namespaces",
        "Own namespaces",
        if shared.is_empty() {
            Verdict::Pass
        } else {
            Verdict::Warn
        },
        if shared.is_empty() {
            "No namespace shared with the host".into()
        } else {
            format!("Shares the host's {}", shared.join(", "))
        },
    );

    let sensitive: Vec<String> = snapshot
        .mounts
        .values()
        .filter(|m| {
            m.kind == "bind" && m.writable && SENSITIVE_PATHS.contains(&normalize_path(&m.source))
        })
        .map(|m| m.source.clone())
        .collect();
    let writable_binds = snapshot
        .mounts
        .values()
        .filter(|m| m.kind == "bind" && m.writable)
        .count();
    check(
        "mounts",
        "No writable system paths",
        if sensitive.is_empty() {
            Verdict::Pass
        } else {
            Verdict::Fail
        },
        if !sensitive.is_empty() {
            format!("Writes to {}", sensitive.join(", "))
        } else if writable_binds > 0 {
            format!("{writable_binds} writable bind mount(s), none of a system path")
        } else {
            "No writable bind mounts".into()
        },
    );

    check(
        "memory",
        "Memory limit",
        if snapshot.memory > 0 {
            Verdict::Pass
        } else {
            Verdict::Warn
        },
        if snapshot.memory > 0 {
            let reservation = if snapshot.memory_reservation > 0 {
                format!(", reserves {}", bytes(snapshot.memory_reservation))
            } else {
                String::new()
            };
            format!("{}{reservation}", bytes(snapshot.memory))
        } else {
            "Unlimited".into()
        },
    );

    let cpu = if snapshot.nano_cpus > 0 {
        #[allow(clippy::cast_precision_loss)]
        let cpus = snapshot.nano_cpus as f64 / 1e9;
        Some(format!("{cpus} CPUs"))
    } else if snapshot.cpu_quota > 0 && snapshot.cpu_period > 0 {
        #[allow(clippy::cast_precision_loss)]
        let cpus = snapshot.cpu_quota as f64 / snapshot.cpu_period as f64;
        Some(format!("{cpus:.2} CPUs"))
    } else if !snapshot.cpuset.is_empty() {
        Some(format!("CPUs {}", snapshot.cpuset))
    } else {
        None
    };
    check(
        "cpu",
        "CPU limit",
        if cpu.is_some() {
            Verdict::Pass
        } else {
            Verdict::Info
        },
        cpu.unwrap_or_else(|| "Unlimited".into()),
    );

    check(
        "pids",
        "Process limit",
        if snapshot.pids_limit > 0 {
            Verdict::Pass
        } else {
            Verdict::Info
        },
        if snapshot.pids_limit > 0 {
            format!("{} processes", snapshot.pids_limit)
        } else {
            "Unlimited".into()
        },
    );

    match role {
        Role::Service => {
            check(
                "restart",
                "Restart policy",
                if snapshot.restart == "no" {
                    Verdict::Warn
                } else {
                    Verdict::Pass
                },
                if snapshot.restart == "no" {
                    "Never restarted: it stays down after a crash or a reboot".into()
                } else {
                    snapshot.restart.clone()
                },
            );
            check(
                "healthcheck",
                "Health check",
                if snapshot.healthcheck.is_some() {
                    Verdict::Pass
                } else {
                    Verdict::Warn
                },
                snapshot.healthcheck.as_ref().map_or_else(
                    || "None: only a crash shows that it doesn't work".into(),
                    |h| h.test.join(" "),
                ),
            );
        }
        Role::Oneshot => {
            check(
                "restart",
                "Restart policy",
                if matches!(snapshot.restart.as_str(), "always" | "unless-stopped") {
                    Verdict::Warn
                } else {
                    Verdict::Pass
                },
                if matches!(snapshot.restart.as_str(), "always" | "unless-stopped") {
                    format!(
                        "{}: a one-shot that is restarted after it completes",
                        snapshot.restart
                    )
                } else {
                    snapshot.restart.clone()
                },
            );
        }
    }

    let image = &snapshot.image;
    let pinned = image.contains("@sha256:");
    let tag = image
        .rsplit_once('/')
        .map_or(image.as_str(), |(_, last)| last)
        .split_once(':')
        .map(|(_, tag)| tag);
    check(
        "image",
        "Image version",
        if pinned { Verdict::Pass } else { Verdict::Info },
        if pinned {
            "Pinned by digest".into()
        } else {
            match tag {
                None | Some("latest") => "Follows latest".into(),
                Some(tag) => format!("Follows the tag {tag}"),
            }
        },
    );

    let published: Vec<String> = snapshot
        .ports
        .iter()
        .filter(|(_, to)| !to.is_empty())
        .map(|(port, to)| format!("{port} → {to}"))
        .collect();
    let everywhere = snapshot.ports.values().any(|to| {
        to.split(' ').any(|b| {
            b.starts_with("*:")
                || b.starts_with("0.0.0.0:")
                || b.starts_with("[::]:")
                || b.starts_with("::")
        })
    });
    check(
        "ports",
        "Published ports",
        if everywhere {
            Verdict::Info
        } else {
            Verdict::Pass
        },
        if published.is_empty() {
            "None".into()
        } else {
            published.join(", ")
        },
    );

    if !snapshot.devices.is_empty() || !snapshot.gpus.is_empty() {
        let devices: Vec<String> = snapshot
            .devices
            .values()
            .cloned()
            .chain(snapshot.gpus.iter().cloned())
            .collect();
        check("devices", "Devices", Verdict::Info, devices.join(", "));
    }

    let (mut earned, mut possible) = (0, 0);
    for c in &checks {
        let w = weight(&c.id);
        match c.verdict {
            Verdict::Info => {}
            Verdict::Pass => {
                earned += w * 2;
                possible += w * 2;
            }
            Verdict::Warn => {
                earned += w / 2;
                possible += w * 2;
            }
            Verdict::Fail => possible += w * 2,
        }
    }
    let score = if possible == 0 {
        100
    } else {
        earned * 100 / possible
    };
    // A failed check is a hole whatever else is in order: one caps the grade at D, two make it an F.
    let fails = checks.iter().filter(|c| c.verdict == Verdict::Fail).count();
    let grade = match score {
        _ if fails >= 2 => "F",
        _ if fails == 1 && score >= 40 => "D",
        90.. => "A",
        75..=89 => "B",
        60..=74 => "C",
        40..=59 => "D",
        _ => "F",
    };
    Audit {
        grade: grade.to_owned(),
        score,
        checks,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::tests::{image_defaults, inspect};

    fn verdict(audit: &Audit, id: &str) -> Verdict {
        audit
            .checks
            .iter()
            .find(|c| c.id == id)
            .map(|c| c.verdict)
            .unwrap()
    }

    #[test]
    fn hardened_container() {
        let mut inspect = inspect();
        inspect.config.user = "65534:65534".into();
        let snapshot = Snapshot::new(&inspect, Some(&image_defaults()));
        let audit = audit(&snapshot, Role::Service);
        assert_eq!(verdict(&audit, "user"), Verdict::Pass);
        assert_eq!(verdict(&audit, "readOnly"), Verdict::Pass);
        assert_eq!(verdict(&audit, "capabilities"), Verdict::Pass);
        assert_eq!(verdict(&audit, "noNewPrivileges"), Verdict::Pass);
        assert_eq!(verdict(&audit, "memory"), Verdict::Pass);
        assert_eq!(verdict(&audit, "healthcheck"), Verdict::Pass);
        assert_eq!(audit.grade, "A", "{audit:?}");
    }

    #[test]
    fn careless_container() {
        let mut inspect = inspect();
        inspect.host_config.readonly_rootfs = false;
        inspect.host_config.cap_drop = vec![];
        inspect.host_config.cap_add = vec!["CAP_SYS_ADMIN".into()];
        inspect.host_config.security_opt = vec![];
        inspect.host_config.memory = 0;
        inspect.mounts.push(crate::model::MountPoint {
            kind: "bind".into(),
            source: "/var/run/docker.sock".into(),
            destination: "/var/run/docker.sock".into(),
            rw: true,
            ..Default::default()
        });
        let snapshot = Snapshot::new(&inspect, None);
        let audit = audit(&snapshot, Role::Service);
        assert_eq!(verdict(&audit, "capabilities"), Verdict::Fail);
        assert_eq!(verdict(&audit, "dockerSocket"), Verdict::Fail);
        assert_eq!(verdict(&audit, "mounts"), Verdict::Pass);
        assert_eq!(audit.grade, "F", "{audit:?}");
    }

    #[test]
    fn writable_system_paths() {
        let mut inspect = inspect();
        inspect.mounts.push(crate::model::MountPoint {
            kind: "bind".into(),
            source: "/etc".into(),
            destination: "/host-etc".into(),
            rw: true,
            ..Default::default()
        });
        let snapshot = Snapshot::new(&inspect, None);
        assert_eq!(
            verdict(&audit(&snapshot, Role::Service), "mounts"),
            Verdict::Fail
        );
    }
}
