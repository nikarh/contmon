//! Configuration: an optional TOML file (`--config`, or `CONTMON_CONFIG`), then environment variables, which win.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::state::Settings;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("reading {0}: {1}")]
    Read(PathBuf, std::io::Error),
    #[error("{0}: {1}")]
    Parse(PathBuf, toml::de::Error),
    #[error("{0}: {1:?} is not {2}")]
    Value(&'static str, String, &'static str),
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

impl Default for Config {
    fn default() -> Self {
        Self {
            listen: SocketAddr::from(([0, 0, 0, 0], 8080)),
            database: PathBuf::from("/data/contmon.db"),
            docker_host: "unix:///var/run/docker.sock".into(),
            retention: "400d".into(),
            log_format: "text".into(),
            health: Health::default(),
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
        config.settings()?;
        config.retention_ms()?;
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
}
