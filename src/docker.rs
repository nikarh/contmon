//! A minimal client of the Docker Engine API: only the read-only calls contmon makes, so that it works behind a
//! socket proxy that allows `GET` of `/_ping`, `/version`, `/events`, `/containers/json`, `/containers/{id}/json`
//! and `/images/{name}/json` and nothing else.
//!
//! Paths carry no API version: the daemon answers with its own, newest one.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::Duration;

use bytes_buf::LineBuffer;
use http_body_util::{BodyExt, Empty};
use hyper::body::{Bytes, Incoming};
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde::de::DeserializeOwned;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;

use crate::model::{ContainerSummary, DockerEvent, ImageInspect, Info, Inspect, Version};

/// A call that takes longer than this failed (the event stream excepted).
const TIMEOUT: Duration = Duration::from_secs(30);
/// Answers larger than this are refused: an inspect is a few kilobytes.
const MAX_BODY: usize = 32 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("connecting to {0}: {1}")]
    Connect(String, std::io::Error),
    #[error("HTTP: {0}")]
    Http(#[from] hyper::Error),
    #[error("request: {0}")]
    Request(#[from] hyper::http::Error),
    #[error("{0} answered {1}: {2}")]
    Status(String, StatusCode, String),
    #[error("not found")]
    NotFound,
    #[error("decoding {0}: {1}")]
    Decode(String, serde_json::Error),
    #[error("the answer to {0} is larger than {MAX_BODY} bytes")]
    TooLarge(String),
    #[error("timed out")]
    Timeout,
    #[error("unsupported Docker host {0:?}: use unix:///path, tcp://host:port or http://host:port")]
    Endpoint(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Endpoint {
    Unix(PathBuf),
    Tcp(String),
}

#[derive(Debug, Clone)]
pub struct Docker {
    endpoint: Endpoint,
}

trait Stream: AsyncRead + AsyncWrite + Send + Unpin + 'static {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin + 'static> Stream for T {}

impl Docker {
    /// `unix:///var/run/docker.sock`, a bare path to a socket, `tcp://host:port` or `http://host:port`.
    pub fn new(host: &str) -> Result<Self, Error> {
        let endpoint = if let Some(path) = host.strip_prefix("unix://") {
            Endpoint::Unix(PathBuf::from(path))
        } else if host.starts_with('/') {
            Endpoint::Unix(PathBuf::from(host))
        } else if let Some(addr) = host
            .strip_prefix("tcp://")
            .or_else(|| host.strip_prefix("http://"))
        {
            let addr = addr.trim_end_matches('/');
            if addr.is_empty() || addr.contains('/') {
                return Err(Error::Endpoint(host.to_owned()));
            }
            Endpoint::Tcp(addr.to_owned())
        } else {
            return Err(Error::Endpoint(host.to_owned()));
        };
        Ok(Self { endpoint })
    }

    fn describe(&self) -> String {
        match &self.endpoint {
            Endpoint::Unix(path) => path.display().to_string(),
            Endpoint::Tcp(addr) => addr.clone(),
        }
    }

    async fn connect(&self) -> Result<Box<dyn Stream>, Error> {
        let connect = async {
            Ok::<Box<dyn Stream>, std::io::Error>(match &self.endpoint {
                Endpoint::Unix(path) => Box::new(tokio::net::UnixStream::connect(path).await?),
                Endpoint::Tcp(addr) => Box::new(tokio::net::TcpStream::connect(addr).await?),
            })
        };
        match tokio::time::timeout(TIMEOUT, connect).await {
            Ok(Ok(stream)) => Ok(stream),
            Ok(Err(e)) => Err(Error::Connect(self.describe(), e)),
            Err(_) => Err(Error::Timeout),
        }
    }

    /// Sends a `GET` on a connection of its own.
    async fn get(&self, path: &str) -> Result<Response<Incoming>, Error> {
        let stream = self.connect().await?;
        let (mut sender, connection) =
            hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
        tokio::spawn(async move {
            if let Err(e) = connection.await {
                tracing::debug!(error = %e, "Docker connection ended");
            }
        });
        let host = match &self.endpoint {
            Endpoint::Unix(_) => "docker",
            Endpoint::Tcp(addr) => addr.as_str(),
        };
        let request = Request::get(path)
            .header(hyper::header::HOST, host)
            .header(hyper::header::USER_AGENT, "contmon")
            .body(Empty::<Bytes>::new())?;
        Ok(sender.send_request(request).await?)
    }

    async fn get_json<T: DeserializeOwned>(&self, path: &str) -> Result<T, Error> {
        let call = async {
            let response = self.get(path).await?;
            let status = response.status();
            let body = http_body_util::Limited::new(response.into_body(), MAX_BODY)
                .collect()
                .await
                .map_err(|_| Error::TooLarge(path.to_owned()))?
                .to_bytes();
            if status == StatusCode::NOT_FOUND {
                return Err(Error::NotFound);
            }
            if !status.is_success() {
                let text = String::from_utf8_lossy(&body);
                return Err(Error::Status(
                    path.to_owned(),
                    status,
                    text.chars().take(300).collect(),
                ));
            }
            serde_json::from_slice(&body).map_err(|e| Error::Decode(path.to_owned(), e))
        };
        tokio::time::timeout(TIMEOUT, call)
            .await
            .map_err(|_| Error::Timeout)?
    }

    pub async fn info(&self) -> Result<Info, Error> {
        self.get_json("/info").await
    }

    pub async fn version(&self) -> Result<Version, Error> {
        self.get_json("/version").await
    }

    /// Every container, running or not.
    pub async fn containers(&self) -> Result<Vec<ContainerSummary>, Error> {
        self.get_json("/containers/json?all=1").await
    }

    pub async fn inspect(&self, id: &str) -> Result<Inspect, Error> {
        self.get_json(&format!("/containers/{}/json", encode(id)))
            .await
    }

    /// An image by id (`sha256:...`) or reference (`name:tag`).
    pub async fn image(&self, name: &str) -> Result<ImageInspect, Error> {
        // Slashes of a repository stay as they are, as the Docker CLI sends them.
        let name = name.split('/').map(encode).collect::<Vec<_>>().join("/");
        self.get_json(&format!("/images/{name}/json")).await
    }

    /// Follows the daemon's container events (and images being pulled or tagged), sending each to `tx`, until the
    /// stream ends, fails or nobody listens. Only the actions contmon handles are asked for: health check runs
    /// (`exec_*`) alone are several a minute.
    pub async fn events(&self, tx: &mpsc::Sender<DockerEvent>) -> Result<(), Error> {
        let filters = serde_json::json!({
            "type": ["container", "image"],
            "event": [
                "create", "start", "restart", "die", "kill", "stop", "oom", "destroy", "rename",
                "pause", "unpause", "update", "health_status", "pull", "tag",
            ],
        });
        let path = format!("/events?filters={}", encode(&filters.to_string()));
        let response = tokio::time::timeout(TIMEOUT, self.get(&path))
            .await
            .map_err(|_| Error::Timeout)??;
        let status = response.status();
        if !status.is_success() {
            return Err(Error::Status(path, status, String::new()));
        }
        let mut body = response.into_body();
        let mut lines = LineBuffer::default();
        while let Some(frame) = body.frame().await {
            let frame = frame?;
            let Some(data) = frame.data_ref() else {
                continue;
            };
            for line in lines.push(data) {
                match serde_json::from_slice::<DockerEvent>(&line) {
                    Ok(event) => {
                        if tx.send(event).await.is_err() {
                            return Ok(());
                        }
                    }
                    Err(e) => tracing::warn!(error = %e, "Skipped an event that couldn't be read"),
                }
            }
        }
        Ok(())
    }
}

/// Percent-encodes what isn't safe in a path segment or query value.
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b':' | b'@') {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

mod bytes_buf {
    /// Splits a byte stream into newline-terminated lines, whatever the chunks.
    #[derive(Default)]
    pub struct LineBuffer {
        pending: Vec<u8>,
    }

    impl LineBuffer {
        pub fn push(&mut self, data: &[u8]) -> Vec<Vec<u8>> {
            self.pending.extend_from_slice(data);
            let mut lines = Vec::new();
            while let Some(at) = self.pending.iter().position(|&b| b == b'\n') {
                let rest = self.pending.split_off(at + 1);
                let mut line = std::mem::replace(&mut self.pending, rest);
                line.pop();
                if !line.iter().all(u8::is_ascii_whitespace) {
                    lines.push(line);
                }
            }
            lines
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoints() {
        assert_eq!(
            Docker::new("unix:///var/run/docker.sock").unwrap().endpoint,
            Endpoint::Unix("/var/run/docker.sock".into())
        );
        assert_eq!(
            Docker::new("/run/proxy/docker.sock").unwrap().endpoint,
            Endpoint::Unix("/run/proxy/docker.sock".into())
        );
        assert_eq!(
            Docker::new("tcp://socket-proxy:2375").unwrap().endpoint,
            Endpoint::Tcp("socket-proxy:2375".into())
        );
        assert_eq!(
            Docker::new("http://192.0.2.1:2375/").unwrap().endpoint,
            Endpoint::Tcp("192.0.2.1:2375".into())
        );
        assert!(Docker::new("ssh://host").is_err());
        assert!(Docker::new("tcp://").is_err());
    }

    #[test]
    fn encodes() {
        assert_eq!(encode("sha256:abc"), "sha256:abc");
        assert_eq!(encode("ghcr.io/a/b:1"), "ghcr.io%2Fa%2Fb:1");
        assert_eq!(encode(r#"{"a":["b"]}"#), "%7B%22a%22:%5B%22b%22%5D%7D");
    }

    #[test]
    fn splits_lines_across_chunks() {
        let mut lines = LineBuffer::default();
        assert_eq!(lines.push(b"{\"a\":"), [] as [std::vec::Vec<u8>; 0]);
        assert_eq!(lines.push(b"1}\n\n{\"b\""), vec![b"{\"a\":1}".to_vec()]);
        assert_eq!(lines.push(b":2}\n"), vec![b"{\"b\":2}".to_vec()]);
    }
}
