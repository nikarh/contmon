//! Configuration: an optional TOML file (`--config`, or `CONTMON_CONFIG`), then environment variables, which win.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::notify;
use crate::state::Settings;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("reading {0}: {1}")]
    Read(PathBuf, std::io::Error),
    #[error("{0}: {1}")]
    Parse(PathBuf, toml::de::Error),
    #[error("{0}: {1:?} is not {2}")]
    Value(&'static str, String, &'static str),
    #[error("notify.alerts: no alert is called {0:?} (there are {1})")]
    Alert(String, String),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Where the UI is served.
    pub listen: SocketAddr,
    /// The SQLite database.
    pub database: PathBuf,
    /// `unix:///var/run/docker.sock`, `tcp://host:2375` (a socket proxy).
    pub docker_host: String,
    /// Events and the status timeline are kept this long.
    pub retention: String,
    /// `text` or `json`.
    pub log_format: String,
    pub health: Health,
    pub notify: Notify,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Health {
    /// This many automatic restarts within `loop_window` are a restart loop.
    pub loop_restarts: usize,
    pub loop_window: String,
    /// A loop is over once the container went this long without a restart.
    pub loop_heal: String,
    /// Still starting (health check not passed) after this long is a problem.
    pub starting_grace: String,
    /// Containers removed this long ago are archived: hidden unless asked for.
    pub archive_after: String,
}

/// Push notifications through ntfy.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Notify {
    /// The ntfy server, `https://ntfy.example.org`: unset, nothing is sent.
    pub url: Option<String>,
    pub topic: String,
    /// An access token, or a file that holds one.
    pub token: Option<String>,
    pub token_file: Option<PathBuf>,
    /// Contmon's own address, for a link to the container's page.
    pub link: Option<String>,
    /// One notification per alert of a container in this long; what happens meanwhile is summed up after it.
    pub cooldown: String,
    /// Containers (by name, or Compose `project/service`) nothing is sent for.
    pub exclude: Vec<String>,
    /// Per alert: `off`, `on`, or a priority (`min`, `low`, `default`, `high`, `urgent`, 1 to 5).
    pub alerts: BTreeMap<String, String>,
}

impl Default for Notify {
    fn default() -> Self {
        Self {
            url: None,
            topic: "contmon".into(),
            token: None,
            token_file: None,
            link: None,
            cooldown: "10m".into(),
            exclude: Vec::new(),
            alerts: BTreeMap::new(),
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            listen: SocketAddr::from(([0, 0, 0, 0], 8080)),
            database: PathBuf::from("/data/contmon.db"),
            docker_host: "unix:///var/run/docker.sock".into(),
            retention: "400d".into(),
            log_format: "text".into(),
            health: Health::default(),
            notify: Notify::default(),
        }
    }
}

impl Default for Health {
    fn default() -> Self {
        Self {
            loop_restarts: 3,
            loop_window: "10m".into(),
            loop_heal: "10m".into(),
            starting_grace: "5m".into(),
            archive_after: "7d".into(),
        }
    }
}

/// `90s`, `10m`, `2h`, `7d` (or plain seconds) in milliseconds.
pub fn duration_ms(s: &str) -> Option<i64> {
    let s = s.trim();
    let (number, unit) = s
        .find(|c: char| !c.is_ascii_digit())
        .map_or((s, ""), |at| s.split_at(at));
    let n: i64 = number.parse().ok()?;
    let unit = match unit.trim() {
        "" | "s" => 1_000,
        "m" => 60_000,
        "h" => 3_600_000,
        "d" => 86_400_000,
        _ => return None,
    };
    n.checked_mul(unit).filter(|ms| *ms > 0)
}

impl Config {
    /// The file (if any), then the environment.
    pub fn load(path: Option<&Path>) -> Result<Self, Error> {
        let env = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
        let path = path
            .map(Path::to_path_buf)
            .or_else(|| env("CONTMON_CONFIG").map(PathBuf::from));
        let mut config = match &path {
            Some(path) => {
                let text =
                    std::fs::read_to_string(path).map_err(|e| Error::Read(path.clone(), e))?;
                toml::from_str(&text).map_err(|e| Error::Parse(path.clone(), e))?
            }
            None => Self::default(),
        };
        if let Some(listen) = env("CONTMON_LISTEN") {
            config.listen = listen
                .parse()
                .map_err(|_| Error::Value("CONTMON_LISTEN", listen, "an address:port"))?;
        }
        if let Some(database) = env("CONTMON_DATABASE") {
            config.database = PathBuf::from(database);
        }
        if let Some(host) = env("CONTMON_DOCKER_HOST").or_else(|| env("DOCKER_HOST")) {
            config.docker_host = host;
        }
        if let Some(retention) = env("CONTMON_RETENTION") {
            config.retention = retention;
        }
        if let Some(format) = env("CONTMON_LOG_FORMAT") {
            config.log_format = format;
        }
        config.notify.apply_env(env);
        config.settings()?;
        config.retention_ms()?;
        config.notify.check()?;
        Ok(config)
    }

    pub fn retention_ms(&self) -> Result<i64, Error> {
        duration_ms(&self.retention)
            .ok_or_else(|| Error::Value("retention", self.retention.clone(), "a duration (400d)"))
    }

    pub fn settings(&self) -> Result<Settings, Error> {
        let d = |name: &'static str, value: &str| {
            duration_ms(value)
                .ok_or_else(|| Error::Value(name, value.to_owned(), "a duration (10m)"))
        };
        let h = &self.health;
        if h.loop_restarts < 2 {
            return Err(Error::Value(
                "health.loop_restarts",
                h.loop_restarts.to_string(),
                "2 or more",
            ));
        }
        Ok(Settings {
            loop_restarts: h.loop_restarts,
            loop_window: d("health.loop_window", &h.loop_window)?,
            loop_heal: d("health.loop_heal", &h.loop_heal)?,
            starting_grace: d("health.starting_grace", &h.starting_grace)?,
            archive_after: d("health.archive_after", &h.archive_after)?,
        })
    }
}

impl Notify {
    fn apply_env(&mut self, env: impl Fn(&str) -> Option<String>) {
        let list = |value: String| {
            value
                .split(',')
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        if let Some(url) = env("CONTMON_NOTIFY_URL") {
            self.url = Some(url);
        }
        if let Some(topic) = env("CONTMON_NOTIFY_TOPIC") {
            self.topic = topic;
        }
        if let Some(token) = env("CONTMON_NOTIFY_TOKEN") {
            self.token = Some(token);
        }
        if let Some(file) = env("CONTMON_NOTIFY_TOKEN_FILE") {
            self.token_file = Some(PathBuf::from(file));
        }
        if let Some(link) = env("CONTMON_NOTIFY_LINK") {
            self.link = Some(link);
        }
        if let Some(cooldown) = env("CONTMON_NOTIFY_COOLDOWN") {
            self.cooldown = cooldown;
        }
        if let Some(exclude) = env("CONTMON_NOTIFY_EXCLUDE") {
            self.exclude = list(exclude);
        }
        // `crash=urgent,healthy=on`: on top of the file's.
        if let Some(alerts) = env("CONTMON_NOTIFY_ALERTS") {
            for item in list(alerts) {
                let (name, level) = item.split_once('=').unwrap_or((&item, "on"));
                self.alerts
                    .insert(name.trim().to_owned(), level.trim().to_owned());
            }
        }
    }

    /// Whether the settings make sense, without reading the token file (`contmon healthcheck` reads this too).
    fn check(&self) -> Result<(), Error> {
        self.resolve(None).map(|_| ())
    }

    /// The settings to send with, `None` when notifications are off. Reads the token file.
    pub fn settings(&self) -> Result<Option<notify::Settings>, Error> {
        let token = match (&self.token, &self.token_file) {
            (Some(token), _) => Some(token.trim().to_owned()),
            (None, Some(file)) => Some(
                std::fs::read_to_string(file)
                    .map_err(|e| Error::Read(file.clone(), e))?
                    .trim()
                    .to_owned(),
            ),
            (None, None) => None,
        };
        self.resolve(token.filter(|t| !t.is_empty()))
    }

    fn resolve(&self, token: Option<String>) -> Result<Option<notify::Settings>, Error> {
        let Some(url) = self.url.as_deref().map(str::trim).filter(|u| !u.is_empty()) else {
            return Ok(None);
        };
        let server = notify::Server::parse(url).ok_or_else(|| {
            Error::Value("notify.url", url.to_owned(), "an http:// or https:// URL")
        })?;
        let topic = self.topic.trim();
        if topic.is_empty()
            || !topic
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(Error::Value(
                "notify.topic",
                self.topic.clone(),
                "a topic name (letters, digits, - and _)",
            ));
        }
        let link = match self
            .link
            .as_deref()
            .map(str::trim)
            .filter(|l| !l.is_empty())
        {
            Some(link) if link.starts_with("http://") || link.starts_with("https://") => {
                Some(link.trim_end_matches('/').to_owned())
            }
            Some(link) => {
                return Err(Error::Value(
                    "notify.link",
                    link.to_owned(),
                    "an http:// or https:// URL",
                ));
            }
            None => None,
        };
        let cooldown = duration_ms(&self.cooldown).ok_or_else(|| {
            Error::Value("notify.cooldown", self.cooldown.clone(), "a duration (10m)")
        })?;
        let mut priorities = notify::Alert::ALL
            .iter()
            .map(|a| (*a, a.default_priority()))
            .collect::<std::collections::HashMap<_, _>>();
        for (name, level) in &self.alerts {
            let alert = notify::Alert::parse(name).ok_or_else(|| {
                let names = notify::Alert::ALL.map(notify::Alert::name).join(", ");
                Error::Alert(name.clone(), names)
            })?;
            let priority = notify::parse_level(level, alert).map_err(|notify::BadLevel| {
                Error::Value(
                    "notify.alerts",
                    level.clone(),
                    "off, on, min, low, default, high, urgent or 1 to 5",
                )
            })?;
            priorities.insert(alert, priority);
        }
        Ok(Some(notify::Settings {
            server,
            topic: topic.to_owned(),
            token,
            link,
            cooldown,
            exclude: self.exclude.iter().map(|e| e.trim().to_owned()).collect(),
            priorities,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(duration_ms("90"), Some(90_000));
        assert_eq!(duration_ms("10m"), Some(600_000));
        assert_eq!(duration_ms("2h"), Some(7_200_000));
        assert_eq!(duration_ms("7d"), Some(604_800_000));
        assert_eq!(duration_ms("0m"), None);
        assert_eq!(duration_ms("5w"), None);
        assert_eq!(duration_ms(""), None);
    }

    #[test]
    fn parses_a_file() {
        let config: Config = toml::from_str(
            r#"
            listen = "127.0.0.1:9000"
            docker_host = "tcp://socket-proxy:2375"
            [health]
            loop_restarts = 5
            "#,
        )
        .unwrap();
        assert_eq!(config.listen.port(), 9000);
        assert_eq!(config.settings().unwrap().loop_restarts, 5);
        assert_eq!(config.settings().unwrap().loop_window, 600_000);
        assert!(toml::from_str::<Config>("nope = 1").is_err());
    }

    #[test]
    fn notifications_are_off_without_a_server() {
        let config = Config::default();
        assert!(config.notify.settings().unwrap().is_none());
    }

    #[test]
    fn notification_settings() {
        let config: Config = toml::from_str(
            r#"
            [notify]
            url = "https://ntfy.example.org/"
            topic = "ops"
            token = " tk_secret\n"
            link = "https://contmon.example.org/"
            cooldown = "5m"
            exclude = ["noisy", "site/batch"]
            [notify.alerts]
            crash = "urgent"
            starting = "off"
            healthy = "on"
            "#,
        )
        .unwrap();
        let s = config.notify.settings().unwrap().unwrap();
        assert!(s.server.tls);
        assert_eq!(s.server.host, "ntfy.example.org");
        assert_eq!(s.topic, "ops");
        assert_eq!(s.token.as_deref(), Some("tk_secret"));
        assert_eq!(s.link.as_deref(), Some("https://contmon.example.org"));
        assert_eq!(s.cooldown, 300_000);
        assert_eq!(s.exclude, ["noisy", "site/batch"]);
        assert_eq!(s.priorities[&notify::Alert::Crash], Some(5));
        assert_eq!(s.priorities[&notify::Alert::Starting], None);
        assert_eq!(s.priorities[&notify::Alert::Healthy], Some(2));
        // The defaults of the others.
        assert_eq!(s.priorities[&notify::Alert::Oom], Some(4));
        assert_eq!(s.priorities[&notify::Alert::Unhealthy], Some(4));
        assert_eq!(s.priorities[&notify::Alert::LoopEnded], None);
        assert_eq!(s.priorities[&notify::Alert::Removed], None);
    }

    #[test]
    fn notification_settings_from_the_environment() {
        let mut notify = Notify::default();
        notify.alerts.insert("oom".into(), "low".into());
        let env = |name: &str| {
            match name {
                "CONTMON_NOTIFY_URL" => Some("http://ntfy"),
                "CONTMON_NOTIFY_TOPIC" => Some("ops"),
                "CONTMON_NOTIFY_EXCLUDE" => Some("noisy, site/batch,"),
                "CONTMON_NOTIFY_ALERTS" => Some("crash=urgent, healthy"),
                "CONTMON_NOTIFY_COOLDOWN" => Some("1h"),
                _ => None,
            }
            .map(str::to_owned)
        };
        notify.apply_env(env);
        let s = notify.settings().unwrap().unwrap();
        assert!(!s.server.tls);
        assert_eq!(s.topic, "ops");
        assert_eq!(s.token, None);
        assert_eq!(s.exclude, ["noisy", "site/batch"]);
        assert_eq!(s.cooldown, 3_600_000);
        assert_eq!(s.priorities[&notify::Alert::Crash], Some(5));
        assert_eq!(s.priorities[&notify::Alert::Healthy], Some(2));
        assert_eq!(s.priorities[&notify::Alert::Oom], Some(2));
    }

    #[test]
    fn token_file() {
        let dir = std::env::temp_dir().join(format!("contmon-token-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("token");
        std::fs::write(&file, "tk_from_file\n").unwrap();
        let mut notify = Notify {
            url: Some("http://ntfy".into()),
            token_file: Some(file.clone()),
            ..Notify::default()
        };
        assert_eq!(
            notify.settings().unwrap().unwrap().token.as_deref(),
            Some("tk_from_file")
        );
        // The token itself wins.
        notify.token = Some("tk_inline".into());
        assert_eq!(
            notify.settings().unwrap().unwrap().token.as_deref(),
            Some("tk_inline")
        );
        notify.token = None;
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(matches!(notify.settings(), Err(Error::Read(..))));
        // Not read while loading: only to send.
        assert!(notify.check().is_ok());
    }

    #[test]
    fn bad_notification_settings() {
        let notify = |toml: &str| {
            toml::from_str::<Config>(&format!("[notify]\nurl = \"http://ntfy\"\n{toml}"))
                .map_err(|e| e.to_string())
                .and_then(|c| c.notify.check().map_err(|e| e.to_string()))
        };
        assert!(notify("").is_ok());
        assert!(notify("[notify.alerts]\ncrash = \"loud\"").is_err());
        let e = notify("[notify.alerts]\nexit = \"high\"").unwrap_err();
        assert!(e.contains("crash, oom, loop"), "{e}");
        assert!(notify("topic = \"a/b\"").is_err());
        assert!(notify("cooldown = \"soon\"").is_err());
        assert!(notify("link = \"contmon.example.org\"").is_err());
        assert!(notify("nope = 1").is_err());
        let bad_url: Config = toml::from_str("[notify]\nurl = \"ntfy.example.org\"").unwrap();
        assert!(bad_url.notify.check().is_err());
    }
}
