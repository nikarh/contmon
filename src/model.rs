//! What the Docker API returns (only the fields Contmon reads) and what Contmon keeps of it: a container's
//! configuration as a [`Snapshot`], comparable across recreations.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};

#[cfg(test)]
use ts_rs::TS;

/// `null` as the type's default: Docker sends `null` for empty lists and maps.
fn nd<'de, D: Deserializer<'de>, T: Default + Deserialize<'de>>(d: D) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Info {
    #[serde(deserialize_with = "nd")]
    pub name: String,
    #[serde(deserialize_with = "nd")]
    pub server_version: String,
    #[serde(deserialize_with = "nd")]
    pub operating_system: String,
    #[serde(rename = "NCPU")]
    pub ncpu: i64,
    pub mem_total: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Version {
    #[serde(deserialize_with = "nd")]
    pub version: String,
    #[serde(deserialize_with = "nd")]
    pub api_version: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct ContainerSummary {
    #[serde(deserialize_with = "nd")]
    pub id: String,
    #[serde(deserialize_with = "nd")]
    pub state: String,
    /// "Up 3 hours (healthy)", "Exited (1) 2 minutes ago": changes with the health and the restarts too.
    #[serde(deserialize_with = "nd")]
    pub status: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct DockerEvent {
    #[serde(rename = "Type", deserialize_with = "nd")]
    pub kind: String,
    #[serde(rename = "Action", deserialize_with = "nd")]
    pub action: String,
    #[serde(rename = "Actor")]
    pub actor: Actor,
    #[serde(rename = "timeNano")]
    pub time_nano: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Actor {
    #[serde(rename = "ID", deserialize_with = "nd")]
    pub id: String,
    /// The container's labels, its `name` and `image`, and the action's own: `exitCode` of a die, `signal` of a
    /// kill, `oldName` of a rename.
    #[serde(rename = "Attributes", deserialize_with = "nd")]
    pub attributes: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Inspect {
    #[serde(deserialize_with = "nd")]
    pub id: String,
    #[serde(deserialize_with = "nd")]
    pub created: String,
    /// With a leading slash.
    #[serde(deserialize_with = "nd")]
    pub name: String,
    pub restart_count: i64,
    /// The image's id, `sha256:...`.
    #[serde(deserialize_with = "nd")]
    pub image: String,
    pub state: State,
    pub config: Config,
    pub host_config: HostConfig,
    #[serde(deserialize_with = "nd")]
    pub mounts: Vec<MountPoint>,
    pub network_settings: NetworkSettings,
}

impl Inspect {
    pub fn name(&self) -> &str {
        self.name.trim_start_matches('/')
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "Docker's state, as Docker has it"
)]
pub struct State {
    /// created, running, paused, restarting, removing, exited or dead.
    #[serde(deserialize_with = "nd")]
    pub status: String,
    pub running: bool,
    pub paused: bool,
    pub restarting: bool,
    #[serde(rename = "OOMKilled")]
    pub oom_killed: bool,
    pub dead: bool,
    pub exit_code: i64,
    #[serde(deserialize_with = "nd")]
    pub error: String,
    #[serde(deserialize_with = "nd")]
    pub started_at: String,
    #[serde(deserialize_with = "nd")]
    pub finished_at: String,
    pub health: Option<Health>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Health {
    /// starting, healthy or unhealthy.
    #[serde(deserialize_with = "nd")]
    pub status: String,
    pub failing_streak: i64,
    #[serde(deserialize_with = "nd")]
    pub log: Vec<HealthLog>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct HealthLog {
    #[serde(deserialize_with = "nd")]
    pub end: String,
    pub exit_code: i64,
    #[serde(deserialize_with = "nd")]
    pub output: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Config {
    #[serde(deserialize_with = "nd")]
    pub user: String,
    #[serde(deserialize_with = "nd")]
    pub env: Vec<String>,
    #[serde(deserialize_with = "nd")]
    pub cmd: Vec<String>,
    #[serde(deserialize_with = "nd")]
    pub entrypoint: Vec<String>,
    /// The image as the container was created with it: `name:tag`, `name@sha256:...` or an id.
    #[serde(deserialize_with = "nd")]
    pub image: String,
    #[serde(deserialize_with = "nd")]
    pub working_dir: String,
    #[serde(deserialize_with = "nd")]
    pub labels: BTreeMap<String, String>,
    pub healthcheck: Option<HealthConfig>,
    #[serde(deserialize_with = "nd")]
    pub stop_signal: String,
    pub stop_timeout: Option<i64>,
    pub tty: bool,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase", default)]
pub struct HealthConfig {
    #[serde(deserialize_with = "nd")]
    pub test: Vec<String>,
    /// Nanoseconds; 0 is the default.
    pub interval: i64,
    pub timeout: i64,
    pub start_period: i64,
    pub start_interval: i64,
    pub retries: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct HostConfig {
    #[serde(deserialize_with = "nd")]
    pub network_mode: String,
    #[serde(deserialize_with = "nd")]
    pub port_bindings: BTreeMap<String, Option<Vec<PortBinding>>>,
    pub restart_policy: RestartPolicy,
    pub auto_remove: bool,
    #[serde(deserialize_with = "nd")]
    pub cap_add: Vec<String>,
    #[serde(deserialize_with = "nd")]
    pub cap_drop: Vec<String>,
    #[serde(deserialize_with = "nd")]
    pub dns: Vec<String>,
    #[serde(deserialize_with = "nd")]
    pub extra_hosts: Vec<String>,
    #[serde(deserialize_with = "nd")]
    pub group_add: Vec<String>,
    #[serde(deserialize_with = "nd")]
    pub ipc_mode: String,
    #[serde(deserialize_with = "nd")]
    pub pid_mode: String,
    #[serde(deserialize_with = "nd")]
    pub userns_mode: String,
    #[serde(deserialize_with = "nd")]
    pub cgroupns_mode: String,
    pub privileged: bool,
    pub readonly_rootfs: bool,
    #[serde(deserialize_with = "nd")]
    pub security_opt: Vec<String>,
    #[serde(deserialize_with = "nd")]
    pub tmpfs: BTreeMap<String, String>,
    #[serde(deserialize_with = "nd")]
    pub runtime: String,
    pub shm_size: i64,
    pub memory: i64,
    pub memory_reservation: i64,
    pub memory_swap: i64,
    pub nano_cpus: i64,
    pub cpu_shares: i64,
    pub cpu_quota: i64,
    pub cpu_period: i64,
    #[serde(deserialize_with = "nd")]
    pub cpuset_cpus: String,
    pub pids_limit: Option<i64>,
    #[serde(deserialize_with = "nd")]
    pub devices: Vec<Device>,
    #[serde(deserialize_with = "nd")]
    pub device_requests: Vec<DeviceRequest>,
    #[serde(deserialize_with = "nd")]
    pub ulimits: Vec<Ulimit>,
    pub oom_kill_disable: Option<bool>,
    pub oom_score_adj: i64,
    pub init: Option<bool>,
    pub log_config: LogConfig,
    #[serde(deserialize_with = "nd")]
    pub sysctls: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct PortBinding {
    #[serde(rename = "HostIp", deserialize_with = "nd")]
    pub host_ip: String,
    #[serde(deserialize_with = "nd")]
    pub host_port: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct RestartPolicy {
    #[serde(deserialize_with = "nd")]
    pub name: String,
    pub maximum_retry_count: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Device {
    #[serde(deserialize_with = "nd")]
    pub path_on_host: String,
    #[serde(deserialize_with = "nd")]
    pub path_in_container: String,
    #[serde(deserialize_with = "nd")]
    pub cgroup_permissions: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct DeviceRequest {
    #[serde(deserialize_with = "nd")]
    pub driver: String,
    pub count: i64,
    #[serde(rename = "DeviceIDs", deserialize_with = "nd")]
    pub device_ids: Vec<String>,
    #[serde(deserialize_with = "nd")]
    pub capabilities: Vec<Vec<String>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Ulimit {
    #[serde(deserialize_with = "nd")]
    pub name: String,
    pub soft: i64,
    pub hard: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct LogConfig {
    #[serde(rename = "Type", deserialize_with = "nd")]
    pub kind: String,
    #[serde(deserialize_with = "nd")]
    pub config: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct MountPoint {
    /// bind, volume, tmpfs, image, npipe or cluster.
    #[serde(rename = "Type", deserialize_with = "nd")]
    pub kind: String,
    /// A volume's name.
    #[serde(deserialize_with = "nd")]
    pub name: String,
    #[serde(deserialize_with = "nd")]
    pub source: String,
    #[serde(deserialize_with = "nd")]
    pub destination: String,
    #[serde(rename = "RW")]
    pub rw: bool,
    #[serde(deserialize_with = "nd")]
    pub propagation: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct NetworkSettings {
    #[serde(deserialize_with = "nd")]
    pub networks: BTreeMap<String, Option<Endpoint>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Endpoint {
    #[serde(deserialize_with = "nd")]
    pub aliases: Vec<String>,
    #[serde(rename = "IPAMConfig")]
    pub ipam_config: Option<IpamConfig>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct IpamConfig {
    #[serde(rename = "IPv4Address", deserialize_with = "nd")]
    pub ipv4: String,
    #[serde(rename = "IPv6Address", deserialize_with = "nd")]
    pub ipv6: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct ImageInspect {
    #[serde(deserialize_with = "nd")]
    pub id: String,
    #[serde(deserialize_with = "nd")]
    pub repo_tags: Vec<String>,
    #[serde(deserialize_with = "nd")]
    pub repo_digests: Vec<String>,
    #[serde(deserialize_with = "nd")]
    pub created: String,
    pub size: i64,
    pub config: Config,
}

// ---------------------------------------------------------------------------------------------------------------------
// What Contmon keeps

/// The parts of an image's configuration a container inherits unless it sets them itself: what a recreation with
/// a new image may change without the container's own configuration changing.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageDefaults {
    pub env: Vec<String>,
    pub cmd: Vec<String>,
    pub entrypoint: Vec<String>,
    pub user: String,
    pub working_dir: String,
    pub labels: BTreeMap<String, String>,
    pub healthcheck: Option<Vec<String>>,
}

impl From<&Config> for ImageDefaults {
    fn from(config: &Config) -> Self {
        Self {
            env: config.env.clone(),
            cmd: config.cmd.clone(),
            entrypoint: config.entrypoint.clone(),
            user: config.user.clone(),
            working_dir: config.working_dir.clone(),
            labels: config.labels.clone(),
            healthcheck: config.healthcheck.as_ref().map(|h| h.test.clone()),
        }
    }
}

/// A mount of a container.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "model.ts"))]
#[serde(rename_all = "camelCase")]
pub struct Mount {
    /// bind, volume, tmpfs, image, ...
    pub kind: String,
    /// A volume's name, or the path on the host.
    pub source: String,
    pub writable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "model.ts"))]
#[serde(rename_all = "camelCase")]
pub struct Healthcheck {
    pub test: Vec<String>,
    /// Seconds; 0 is Docker's default.
    pub interval: i64,
    pub timeout: i64,
    pub start_period: i64,
    pub retries: i64,
}

/// A container's configuration, as it takes effect. Comparing the snapshots of the containers that followed each
/// other under one name tells what changed; `from_image` names what the image provided, which isn't a change of the
/// container's own configuration when only the image changed.
///
/// Values of environment variables the container sets itself are kept only as a hash: they may be secrets.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "model.ts"))]
#[serde(rename_all = "camelCase", default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "Docker's settings, as Docker has them"
)]
pub struct Snapshot {
    pub image: String,
    pub command: Vec<String>,
    pub entrypoint: Vec<String>,
    /// Empty: the image's default, root unless the image says otherwise.
    pub user: String,
    pub working_dir: String,
    pub env: BTreeMap<String, String>,
    pub labels: BTreeMap<String, String>,
    /// `no`, `always`, `unless-stopped`, `on-failure` or `on-failure:N`.
    pub restart: String,
    pub auto_remove: bool,
    /// Bytes; 0 is unlimited.
    pub memory: i64,
    pub memory_reservation: i64,
    pub memory_swap: i64,
    /// Billionths of a CPU; 0 is unlimited.
    pub nano_cpus: i64,
    pub cpu_shares: i64,
    pub cpu_quota: i64,
    pub cpu_period: i64,
    pub cpuset: String,
    /// 0 is unlimited.
    pub pids_limit: i64,
    pub shm_size: i64,
    pub cap_add: Vec<String>,
    pub cap_drop: Vec<String>,
    pub privileged: bool,
    pub read_only: bool,
    pub security_opt: Vec<String>,
    pub network_mode: String,
    /// By network: its aliases and fixed addresses.
    pub networks: BTreeMap<String, String>,
    /// By container port (`80/tcp`): where it is published on the host.
    pub ports: BTreeMap<String, String>,
    /// By path in the container.
    pub mounts: BTreeMap<String, Mount>,
    pub tmpfs: BTreeMap<String, String>,
    /// By path in the container: the host's device.
    pub devices: BTreeMap<String, String>,
    pub gpus: Vec<String>,
    pub ulimits: BTreeMap<String, String>,
    pub sysctls: BTreeMap<String, String>,
    pub group_add: Vec<String>,
    pub dns: Vec<String>,
    pub extra_hosts: Vec<String>,
    pub ipc_mode: String,
    pub pid_mode: String,
    pub userns_mode: String,
    pub cgroupns_mode: String,
    pub init: bool,
    pub runtime: String,
    pub oom_score_adj: i64,
    pub oom_kill_disable: bool,
    pub healthcheck: Option<Healthcheck>,
    pub stop_signal: String,
    pub stop_timeout: Option<i64>,
    pub tty: bool,
    /// The driver and its options.
    pub log: String,
    /// Paths (as in a [`Change`]) whose value the image provided.
    pub from_image: Vec<String>,
}

/// Labels Docker Compose sets that change with every recreation, or repeat what is compared anyway.
fn volatile_label(key: &str) -> bool {
    key.starts_with("com.docker.compose.")
        || key.starts_with("desktop.docker.io/")
        || key == "org.opencontainers.image.created"
}

/// A short hash of a value that may be secret: enough to tell that it changed.
fn hash(value: &str) -> String {
    let digest = Sha256::digest(value.as_bytes());
    let mut out = String::from("sha256:");
    for b in digest.iter().take(6) {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn sorted(values: &[String]) -> Vec<String> {
    let mut values = values.to_vec();
    values.sort();
    values.dedup();
    values
}

fn secs(nanos: i64) -> i64 {
    nanos / 1_000_000_000
}

impl Snapshot {
    /// The snapshot of a container, with what its image (when known) provided.
    #[expect(clippy::too_many_lines, reason = "one setting after another")]
    pub fn new(inspect: &Inspect, image: Option<&ImageDefaults>) -> Self {
        let config = &inspect.config;
        let host = &inspect.host_config;
        let mut from_image = Vec::new();

        let image_env: BTreeMap<&str, &str> =
            image.map_or_default(|i| i.env.iter().filter_map(|e| e.split_once('=')).collect());
        let mut env = BTreeMap::new();
        for entry in &config.env {
            let (key, value) = entry.split_once('=').unwrap_or((entry.as_str(), ""));
            if image_env.get(key) == Some(&value) {
                from_image.push(format!("env.{key}"));
                env.insert(key.to_owned(), value.to_owned());
            } else {
                env.insert(key.to_owned(), hash(value));
            }
        }

        let mut labels = BTreeMap::new();
        for (key, value) in &config.labels {
            if volatile_label(key) {
                continue;
            }
            if image.is_some_and(|i| i.labels.get(key) == Some(value)) {
                from_image.push(format!("labels.{key}"));
            }
            labels.insert(key.clone(), value.clone());
        }

        if let Some(image) = image {
            let mut inherited = |name: &str, same: bool| {
                if same {
                    from_image.push(name.to_owned());
                }
            };
            inherited("command", image.cmd == config.cmd);
            inherited("entrypoint", image.entrypoint == config.entrypoint);
            inherited("user", image.user == config.user);
            inherited("workingDir", image.working_dir == config.working_dir);
            inherited(
                "healthcheck",
                image.healthcheck.as_ref() == config.healthcheck.as_ref().map(|h| &h.test),
            );
        }

        let restart = match (
            host.restart_policy.name.as_str(),
            host.restart_policy.maximum_retry_count,
        ) {
            ("" | "no", _) => "no".to_owned(),
            ("on-failure", n) if n > 0 => format!("on-failure:{n}"),
            (name, _) => name.to_owned(),
        };

        let networks = inspect
            .network_settings
            .networks
            .iter()
            .map(|(name, endpoint)| {
                let mut parts: Vec<String> = Vec::new();
                if let Some(endpoint) = endpoint {
                    // Docker adds the container's short id as an alias of its own: it changes with every recreation.
                    let short = inspect.id.get(..12).unwrap_or_default();
                    let aliases: Vec<&String> = endpoint
                        .aliases
                        .iter()
                        .filter(|a| a.as_str() != short)
                        .collect();
                    if !aliases.is_empty() {
                        parts.push(format!(
                            "aliases {}",
                            aliases
                                .iter()
                                .map(|a| a.as_str())
                                .collect::<Vec<_>>()
                                .join(" ")
                        ));
                    }
                    if let Some(ipam) = &endpoint.ipam_config {
                        for ip in [&ipam.ipv4, &ipam.ipv6] {
                            if !ip.is_empty() {
                                parts.push(ip.clone());
                            }
                        }
                    }
                }
                (name.clone(), parts.join(", "))
            })
            .collect();

        let ports = host
            .port_bindings
            .iter()
            .map(|(port, bindings)| {
                let published = bindings
                    .iter()
                    .flatten()
                    .map(|b| {
                        let ip = if b.host_ip.is_empty() {
                            "*"
                        } else {
                            &b.host_ip
                        };
                        format!("{ip}:{}", b.host_port)
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                (port.clone(), published)
            })
            .collect();

        let mounts = inspect
            .mounts
            .iter()
            .map(|m| {
                let source = if m.kind == "volume" && !m.name.is_empty() {
                    m.name.clone()
                } else {
                    m.source.clone()
                };
                (
                    m.destination.clone(),
                    Mount {
                        kind: m.kind.clone(),
                        source,
                        writable: m.rw,
                    },
                )
            })
            .collect();

        let devices = host
            .devices
            .iter()
            .map(|d| {
                (
                    d.path_in_container.clone(),
                    format!("{} {}", d.path_on_host, d.cgroup_permissions)
                        .trim()
                        .to_owned(),
                )
            })
            .collect();
        let gpus = host
            .device_requests
            .iter()
            .map(|r| {
                let caps = r.capabilities.iter().flatten().cloned().collect::<Vec<_>>();
                let which = if r.device_ids.is_empty() {
                    if r.count < 0 {
                        "all".to_owned()
                    } else {
                        r.count.to_string()
                    }
                } else {
                    r.device_ids.join(",")
                };
                format!("{} {which} {}", r.driver, caps.join(","))
                    .trim()
                    .to_owned()
            })
            .collect();

        let log = std::iter::once(host.log_config.kind.clone())
            .chain(
                host.log_config
                    .config
                    .iter()
                    .map(|(k, v)| format!("{k}={v}")),
            )
            .collect::<Vec<_>>()
            .join(" ");

        let healthcheck = config.healthcheck.as_ref().and_then(|h| {
            // ["NONE"] disables the image's check.
            if h.test.is_empty() || h.test.first().is_some_and(|t| t == "NONE") {
                return None;
            }
            Some(Healthcheck {
                test: h.test.clone(),
                interval: secs(h.interval),
                timeout: secs(h.timeout),
                start_period: secs(h.start_period),
                retries: h.retries,
            })
        });

        Self {
            image: config.image.clone(),
            command: config.cmd.clone(),
            entrypoint: config.entrypoint.clone(),
            user: config.user.clone(),
            working_dir: config.working_dir.clone(),
            env,
            labels,
            restart,
            auto_remove: host.auto_remove,
            memory: host.memory,
            memory_reservation: host.memory_reservation,
            memory_swap: host.memory_swap,
            nano_cpus: host.nano_cpus,
            cpu_shares: host.cpu_shares,
            cpu_quota: host.cpu_quota,
            cpu_period: host.cpu_period,
            cpuset: host.cpuset_cpus.clone(),
            pids_limit: host.pids_limit.unwrap_or(0).max(0),
            shm_size: host.shm_size,
            cap_add: sorted(&host.cap_add),
            cap_drop: sorted(&host.cap_drop),
            privileged: host.privileged,
            read_only: host.readonly_rootfs,
            security_opt: sorted(&host.security_opt),
            network_mode: host.network_mode.clone(),
            networks,
            ports,
            mounts,
            tmpfs: host.tmpfs.clone(),
            devices,
            gpus,
            ulimits: host
                .ulimits
                .iter()
                .map(|u| (u.name.clone(), format!("{}:{}", u.soft, u.hard)))
                .collect(),
            sysctls: host.sysctls.clone(),
            group_add: sorted(&host.group_add),
            dns: host.dns.clone(),
            extra_hosts: sorted(&host.extra_hosts),
            ipc_mode: host.ipc_mode.clone(),
            pid_mode: host.pid_mode.clone(),
            userns_mode: host.userns_mode.clone(),
            cgroupns_mode: host.cgroupns_mode.clone(),
            init: host.init.unwrap_or(false),
            runtime: host.runtime.clone(),
            oom_score_adj: host.oom_score_adj,
            oom_kill_disable: host.oom_kill_disable.unwrap_or(false),
            healthcheck,
            stop_signal: config.stop_signal.clone(),
            stop_timeout: config.stop_timeout,
            tty: config.tty,
            log,
            from_image,
        }
    }

    /// Every setting as `path → value`, the paths as a [`Change`] names them. Unset (empty) settings are left out.
    fn flatten(&self) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        let mut value = serde_json::to_value(self).unwrap_or_default();
        if let Some(object) = value.as_object_mut() {
            object.remove("fromImage");
        }
        flatten_into("", &value, &mut out);
        out
    }

    fn is_from_image(&self, path: &str) -> bool {
        self.from_image.iter().any(|p| {
            path == p
                || path
                    .strip_prefix(p.as_str())
                    .is_some_and(|rest| rest.starts_with('.'))
        })
    }

    /// What changed from `old` to `self`, leaving out what only the image changed.
    pub fn diff(&self, old: &Self) -> Vec<Change> {
        let old_values = old.flatten();
        let new_values = self.flatten();
        let paths: BTreeSet<&String> = old_values.keys().chain(new_values.keys()).collect();
        paths
            .into_iter()
            .filter_map(|path| {
                let before = old_values.get(path);
                let after = new_values.get(path);
                if before == after {
                    return None;
                }
                // Inherited from the image before and after (or gone with it): the image's doing.
                let old_inherited = before.is_none() || old.is_from_image(path);
                let new_inherited = after.is_none() || self.is_from_image(path);
                if old_inherited && new_inherited {
                    return None;
                }
                // The image itself is told apart by the recreation, as an image update.
                if path == "image" {
                    return None;
                }
                Some(Change {
                    path: path.clone(),
                    old: before.cloned(),
                    new: after.cloned(),
                })
            })
            .collect()
    }
}

fn flatten_into(prefix: &str, value: &serde_json::Value, out: &mut BTreeMap<String, String>) {
    use serde_json::Value;
    let join = |key: &str| {
        if prefix.is_empty() {
            key.to_owned()
        } else {
            format!("{prefix}.{key}")
        }
    };
    match value {
        Value::Null | Value::Bool(false) => {}
        Value::Number(n) if n.as_i64() == Some(0) => {}
        Value::String(s) if s.is_empty() => {}
        Value::Array(items) if items.is_empty() => {}
        Value::Object(map) => {
            for (key, value) in map {
                flatten_into(&join(key), value, out);
            }
        }
        Value::Array(items) => {
            let text = items
                .iter()
                .map(|i| i.as_str().map_or_else(|| i.to_string(), str::to_owned))
                .collect::<Vec<_>>()
                .join(" ");
            out.insert(prefix.to_owned(), text);
        }
        Value::String(s) => {
            out.insert(prefix.to_owned(), s.clone());
        }
        other => {
            out.insert(prefix.to_owned(), other.to_string());
        }
    }
}

/// One setting that differs between two snapshots. `None` is unset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "model.ts"))]
pub struct Change {
    /// `memory`, `env.TZ`, `mounts./data.writable`, ...
    pub path: String,
    pub old: Option<String>,
    pub new: Option<String>,
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// An inspect as Docker returns it, trimmed.
    pub const INSPECT: &str = r#"{
        "Id": "aaaaaaaaaaaa1111111111111111111111111111111111111111111111111111",
        "Created": "2026-11-29T04:43:46.5Z",
        "Name": "/web",
        "RestartCount": 0,
        "Image": "sha256:1111",
        "State": {"Status": "running", "Running": true, "Paused": false, "Restarting": false,
            "OOMKilled": false, "Dead": false, "ExitCode": 0, "Error": "",
            "StartedAt": "2026-11-29T04:43:47Z", "FinishedAt": "0001-01-01T00:00:00Z",
            "Health": {"Status": "healthy", "FailingStreak": 0, "Log": [
                {"Start": "2026-11-29T04:44:17Z", "End": "2026-11-29T04:44:17Z", "ExitCode": 0, "Output": "ok"}]}},
        "Config": {"User": "", "Env": ["TZ=UTC", "PASSWORD=hunter2", "PATH=/usr/bin"], "Cmd": ["serve"],
            "Entrypoint": null, "Image": "example/web:1", "WorkingDir": "/app",
            "Labels": {"com.docker.compose.project": "site", "com.docker.compose.service": "web",
                "org.opencontainers.image.version": "1.0", "app": "web"},
            "Healthcheck": {"Test": ["CMD", "/web", "healthcheck"], "Interval": 30000000000}},
        "HostConfig": {"NetworkMode": "site_default",
            "PortBindings": {"8080/tcp": [{"HostIp": "", "HostPort": "8080"}]},
            "RestartPolicy": {"Name": "unless-stopped", "MaximumRetryCount": 0},
            "CapAdd": null, "CapDrop": ["ALL"], "Privileged": false, "ReadonlyRootfs": true,
            "SecurityOpt": ["no-new-privileges:true"], "Memory": 104857600, "PidsLimit": null,
            "LogConfig": {"Type": "json-file", "Config": {}}},
        "Mounts": [{"Type": "volume", "Name": "site_data", "Source": "/var/lib/docker/volumes/site_data/_data",
            "Destination": "/data", "Mode": "z", "RW": true, "Propagation": ""}],
        "NetworkSettings": {"Networks": {"site_default": {"Aliases": ["web", "aaaaaaaaaaaa"], "IPAMConfig": null}}}
    }"#;

    pub fn image_defaults() -> ImageDefaults {
        ImageDefaults {
            env: vec!["PATH=/usr/bin".into()],
            cmd: vec!["serve".into()],
            labels: [("org.opencontainers.image.version".into(), "1.0".into())].into(),
            ..ImageDefaults::default()
        }
    }

    pub fn inspect() -> Inspect {
        serde_json::from_str(INSPECT).unwrap()
    }

    #[test]
    fn snapshots_hide_secrets_and_volatile_labels() {
        let snapshot = Snapshot::new(&inspect(), Some(&image_defaults()));
        assert_eq!(snapshot.env["PATH"], "/usr/bin");
        assert!(snapshot.env["PASSWORD"].starts_with("sha256:"));
        assert!(!snapshot.labels.contains_key("com.docker.compose.project"));
        assert_eq!(snapshot.labels["app"], "web");
        assert_eq!(snapshot.networks["site_default"], "aliases web");
        assert_eq!(snapshot.ports["8080/tcp"], "*:8080");
        assert_eq!(snapshot.mounts["/data"].source, "site_data");
        assert_eq!(snapshot.restart, "unless-stopped");
        assert!(snapshot.from_image.contains(&"command".to_owned()));
        assert_eq!(snapshot.healthcheck.as_ref().unwrap().interval, 30);
    }

    #[test]
    fn diffs_leave_out_what_the_image_changed() {
        let old = Snapshot::new(&inspect(), Some(&image_defaults()));

        // A new image: another version label, another PATH and command, all from the image.
        let mut newer = inspect();
        newer.config.image = "example/web:2".into();
        newer.config.env = vec![
            "TZ=UTC".into(),
            "PASSWORD=hunter2".into(),
            "PATH=/bin".into(),
        ];
        newer.config.cmd = vec!["run".into()];
        newer
            .config
            .labels
            .insert("org.opencontainers.image.version".into(), "2.0".into());
        let mut defaults = image_defaults();
        defaults.env = vec!["PATH=/bin".into()];
        defaults.cmd = vec!["run".into()];
        defaults.labels = [("org.opencontainers.image.version".into(), "2.0".into())].into();
        let new = Snapshot::new(&newer, Some(&defaults));
        assert_eq!(new.diff(&old), vec![]);

        // The container's own settings.
        let mut changed = newer.clone();
        changed.host_config.memory = 0;
        changed.host_config.cap_add = vec!["NET_ADMIN".into()];
        changed.config.env = vec!["TZ=Etc/UTC".into(), "PATH=/bin".into()];
        changed.mounts[0].rw = false;
        let new = Snapshot::new(&changed, Some(&defaults));
        let paths: Vec<_> = new.diff(&old).into_iter().map(|c| c.path).collect();
        assert_eq!(
            paths,
            [
                "capAdd",
                "env.PASSWORD",
                "env.TZ",
                "memory",
                "mounts./data.writable"
            ]
        );
        let memory = new.diff(&old).into_iter().find(|c| c.path == "memory");
        assert_eq!(
            memory,
            Some(Change {
                path: "memory".into(),
                old: Some("104857600".into()),
                new: None
            })
        );
    }
}
