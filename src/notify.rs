//! Push notifications through [ntfy](https://ntfy.sh): an alert for each event that needs someone's attention (a
//! crash, an OOM kill, a restart loop, a failing health check), optionally when it is over.
//!
//! Alerts come from the events the state derives ([`crate::state`]) once they are saved: what was known before
//! contmon restarted isn't derived again, so it isn't sent again. The monitor hands them over without waiting; a
//! task of their own coalesces them (one notification per alert of a container in [`Settings::cooldown`], what
//! happens meanwhile summed up after it) and another sends them, retrying for a while.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper::{Request, StatusCode, Uri};
use hyper_util::rt::TokioIo;
use serde::Serialize;
use serde_json::Value;
use tokio::sync::mpsc;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::{self, ClientConfig, RootCertStore, pki_types::ServerName};

use crate::identity;
use crate::state::{Kind, Severity, Slot};
use crate::time::now_ms;

/// A request that takes longer than this failed.
const TIMEOUT: Duration = Duration::from_secs(30);
/// A notification that couldn't be sent for this long is dropped.
const GIVE_UP_AFTER: Duration = Duration::from_mins(10);
const MAX_BACKOFF: Duration = Duration::from_secs(60);
/// Alerts waiting to be coalesced, and notifications waiting to be sent: when full, new ones are dropped.
const QUEUE: usize = 256;
/// An OOM kill Docker reports as an event and the exit it causes, this close together, are one.
const SAME_OOM: i64 = 60_000;
/// Health check output in a notification is cut to this many characters.
const MAX_OUTPUT: usize = 500;

/// What is worth a notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Alert {
    /// A service exited without being asked to (non-zero, or 0 when it should keep running), or a one-shot failed.
    Crash,
    Oom,
    /// A restart loop started.
    Loop,
    LoopEnded,
    Unhealthy,
    /// Healthy again.
    Healthy,
    /// Still starting (its health check not passed) after `health.starting_grace`.
    Starting,
    /// A service left without a container.
    Removed,
}

/// Alerts that are about the same thing: the failure and its recovery, rate-limited together.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Family {
    Exit,
    Oom,
    Loop,
    Health,
    Removed,
}

impl Alert {
    pub const ALL: [Self; 8] = [
        Self::Crash,
        Self::Oom,
        Self::Loop,
        Self::LoopEnded,
        Self::Unhealthy,
        Self::Healthy,
        Self::Starting,
        Self::Removed,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Crash => "crash",
            Self::Oom => "oom",
            Self::Loop => "loop",
            Self::LoopEnded => "loop_ended",
            Self::Unhealthy => "unhealthy",
            Self::Healthy => "healthy",
            Self::Starting => "starting",
            Self::Removed => "removed",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.name() == name)
    }

    fn family(self) -> Family {
        match self {
            Self::Crash => Family::Exit,
            Self::Oom => Family::Oom,
            Self::Loop | Self::LoopEnded => Family::Loop,
            Self::Unhealthy | Self::Healthy | Self::Starting => Family::Health,
            Self::Removed => Family::Removed,
        }
    }

    fn recovery(self) -> bool {
        matches!(self, Self::LoopEnded | Self::Healthy)
    }

    /// Its priority when it is on.
    fn on_priority(self) -> u8 {
        match self {
            Self::Crash | Self::Oom | Self::Loop | Self::Unhealthy => 4,
            Self::Starting | Self::Removed => 3,
            Self::LoopEnded | Self::Healthy => 2,
        }
    }

    /// `None`: off unless turned on. Recoveries and removals (usually intended) are off.
    pub fn default_priority(self) -> Option<u8> {
        match self {
            Self::LoopEnded | Self::Healthy | Self::Removed => None,
            _ => Some(self.on_priority()),
        }
    }

    fn what(self) -> &'static str {
        match self {
            Self::Crash => "crashed",
            Self::Oom => "out of memory",
            Self::Loop => "restart loop",
            Self::LoopEnded => "restart loop over",
            Self::Unhealthy => "unhealthy",
            Self::Healthy => "healthy again",
            Self::Starting => "still starting",
            Self::Removed => "removed",
        }
    }

    /// ntfy shows tags that are emoji names as emojis, the others as text.
    fn tags(self) -> Vec<String> {
        let emoji = match self {
            Self::Crash => "boom",
            Self::Oom => "skull",
            Self::Loop => "repeat",
            Self::Unhealthy => "warning",
            Self::Starting => "hourglass",
            Self::Removed => "wastebasket",
            Self::LoopEnded | Self::Healthy => "white_check_mark",
        };
        vec![emoji.to_owned(), self.name().to_owned()]
    }
}

/// Not `off`, `on` or a priority.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BadLevel;

/// `off`, `on` (the alert's own priority) or a priority: a name or 1 to 5. `None` is off.
pub fn parse_level(level: &str, alert: Alert) -> Result<Option<u8>, BadLevel> {
    Ok(Some(match level.trim().to_ascii_lowercase().as_str() {
        "off" | "false" | "no" => return Ok(None),
        "on" | "true" | "yes" => alert.on_priority(),
        "min" | "1" => 1,
        "low" | "2" => 2,
        "default" | "3" => 3,
        "high" | "4" => 4,
        "urgent" | "max" | "5" => 5,
        _ => return Err(BadLevel),
    }))
}

/// The alert an event is, if any.
pub fn classify(kind: Kind, severity: Severity, data: &Value) -> Option<Alert> {
    let flag = |key: &str| data.get(key).and_then(Value::as_bool).unwrap_or(false);
    match kind {
        Kind::Oom => Some(Alert::Oom),
        Kind::Exited if flag("oom") => Some(Alert::Oom),
        // Critical: a crash, a kill nobody asked for, a failed one-shot; a warning: a service that exited with 0.
        Kind::Exited if matches!(severity, Severity::Critical | Severity::Warning) => {
            Some(Alert::Crash)
        }
        // Restarts found afterwards, of exits that weren't seen.
        Kind::Restarted if flag("missed") => Some(Alert::Crash),
        Kind::LoopStarted => Some(Alert::Loop),
        Kind::LoopEnded => Some(Alert::LoopEnded),
        Kind::Health => match data.get("status").and_then(Value::as_str) {
            Some("unhealthy") => Some(Alert::Unhealthy),
            Some("healthy") => Some(Alert::Healthy),
            Some("starting") => Some(Alert::Starting),
            _ => None,
        },
        Kind::Removed if severity == Severity::Warning => Some(Alert::Removed),
        _ => None,
    }
}

/// Where ntfy is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    pub tls: bool,
    pub host: String,
    pub port: u16,
    /// What the `Host` header says.
    pub authority: String,
    /// Where to publish: the server's root (ntfy behind a path prefix: the prefix).
    pub path: String,
}

impl Server {
    /// `http://ntfy`, `https://ntfy.example.org`, `http://[2001:db8::1]:8080/ntfy`.
    pub fn parse(url: &str) -> Option<Self> {
        let uri: Uri = url.trim().parse().ok()?;
        let tls = match uri.scheme_str()? {
            "https" => true,
            "http" => false,
            _ => return None,
        };
        let authority = uri.authority()?;
        if authority.as_str().contains('@') {
            return None;
        }
        let host = authority
            .host()
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_owned();
        if host.is_empty() || uri.query().is_some() {
            return None;
        }
        let path = match uri.path() {
            "" => "/".to_owned(),
            path => path.to_owned(),
        };
        Some(Self {
            tls,
            port: authority.port_u16().unwrap_or(if tls { 443 } else { 80 }),
            host,
            authority: authority.as_str().to_owned(),
            path,
        })
    }
}

#[derive(Debug, Clone)]
pub struct Settings {
    pub server: Server,
    pub topic: String,
    pub token: Option<String>,
    /// contmon's address, without a trailing slash.
    pub link: Option<String>,
    pub cooldown: i64,
    pub exclude: Vec<String>,
    /// Each alert's priority, `None` when it is off.
    pub priorities: HashMap<Alert, Option<u8>>,
}

impl Settings {
    fn priority(&self, alert: Alert) -> Option<u8> {
        self.priorities
            .get(&alert)
            .copied()
            .unwrap_or_else(|| alert.default_priority())
    }

    /// Whether a container is left out: by the configuration, or by its label.
    fn excluded(&self, slot: &Slot, labels: Option<&BTreeMap<String, String>>) -> bool {
        let compose = slot
            .project
            .as_ref()
            .zip(slot.service.as_ref())
            .map(|(p, s)| format!("{p}/{s}"));
        self.exclude
            .iter()
            .any(|e| *e == slot.name || compose.as_ref() == Some(e))
            || labels
                .and_then(|l| l.get(identity::NOTIFY_LABEL))
                .is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "false" | "0" | "no"))
    }
}

/// An event, as the state derived it.
#[derive(Debug, Clone, Copy)]
pub struct Event<'a> {
    pub kind: Kind,
    pub severity: Severity,
    pub message: &'a str,
    pub data: &'a Value,
}

/// An alert of a container, before coalescing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub alert: Alert,
    /// The event says on its own that something is over (not only a passed health check).
    pub recovers: bool,
    pub slot: i64,
    pub title: String,
    pub lines: Vec<String>,
    pub priority: u8,
    /// Alerts of the same kind folded into this one, and failures between the last one and this recovery.
    pub repeated: u32,
    pub flapped: u32,
}

/// What an event of a tracked container is worth: `None` when nothing, or not for this container.
pub fn notice(
    settings: &Settings,
    event: Event<'_>,
    slot: &Slot,
    labels: Option<&BTreeMap<String, String>>,
    host: &str,
) -> Option<Notice> {
    let alert = classify(event.kind, event.severity, event.data)?;
    let priority = settings.priority(alert)?;
    if settings.excluded(slot, labels) {
        return None;
    }
    let data = event.data;
    let what = match alert {
        Alert::Crash if event.message.starts_with("Failed") => "failed",
        Alert::Crash if event.message.starts_with("Killed") => "killed",
        Alert::Crash if event.message.starts_with("Restarted") => "restarted",
        Alert::Crash if data.get("exitCode").and_then(Value::as_i64) == Some(0) => "exited",
        _ => alert.what(),
    };
    let mut lines = vec![event.message.to_owned()];
    if alert == Alert::Unhealthy
        && let Some(output) = data.get("output").and_then(Value::as_str)
    {
        let output = output.trim();
        // The event's message has its first line already.
        if output.lines().count() > 1 || !event.message.contains(output) {
            let mut cut: String = output.chars().take(MAX_OUTPUT).collect();
            if cut.len() < output.len() {
                cut.push('…');
            }
            lines.push(cut);
        }
    }
    if alert == Alert::Loop
        && let Some(code) = data.get("exitCode").and_then(Value::as_i64)
    {
        lines.push(format!("Last exit code {code}"));
    }
    if matches!(alert, Alert::Crash | Alert::Loop) {
        match slot.restarts.len() {
            0 => {}
            1 => lines.push("1 automatic restart in the last 24 hours".to_owned()),
            n => lines.push(format!("{n} automatic restarts in the last 24 hours")),
        }
    }
    if data.get("missed").and_then(Value::as_bool) == Some(true) {
        lines.push("Found afterwards: contmon wasn't watching when it happened".to_owned());
    }
    if !host.is_empty() {
        lines.push(format!("Host: {host}"));
    }
    Some(Notice {
        alert,
        recovers: event.severity == Severity::Good || alert == Alert::LoopEnded,
        slot: slot.id,
        title: format!("{}: {what}", slot.name),
        lines,
        priority,
        repeated: 0,
        flapped: 0,
    })
}

/// What one container's alerts of a family last were.
#[derive(Debug)]
struct Entry {
    /// The last failure sent, and when.
    alert: Alert,
    sent_at: i64,
    /// A failure was sent, and no recovery since.
    outstanding: bool,
    /// The newest failure held back, and how many were.
    pending: Option<Notice>,
}

/// One notification per alert of a container in a cooldown: the same failures meanwhile are summed up in one after
/// it, the newest with how many there were (another failure of the family, unhealthy after starting too long, is
/// news). A recovery is sent at once, but only of a failure that was sent:
/// so a flapping health check is two notifications per cooldown at most, and the last one says how it is now.
#[derive(Debug)]
pub struct Limiter {
    cooldown: i64,
    entries: HashMap<(i64, Family), Entry>,
}

impl Limiter {
    pub fn new(cooldown: i64) -> Self {
        Self {
            cooldown,
            entries: HashMap::new(),
        }
    }

    /// What to send now of an alert, if anything.
    pub fn offer(&mut self, mut notice: Notice, now: i64) -> Option<Notice> {
        let family = notice.alert.family();
        let key = (notice.slot, family);
        if notice.alert.recovery() {
            let Some(entry) = self.entries.get_mut(&key) else {
                // Nothing known of the failure (contmon restarted since): the event says whether it was one.
                return notice.recovers.then_some(notice);
            };
            notice.flapped = entry.pending.take().map_or(0, |p| p.repeated);
            if !entry.outstanding {
                return None;
            }
            entry.outstanding = false;
            return Some(notice);
        }
        // A loop sums up the crashes before it.
        if notice.alert == Alert::Loop {
            for family in [Family::Exit, Family::Oom] {
                if let Some(entry) = self.entries.get_mut(&(notice.slot, family)) {
                    entry.pending = None;
                }
            }
        }
        match self.entries.get_mut(&key) {
            Some(entry) if entry.alert == notice.alert && now - entry.sent_at < self.cooldown => {
                if family == Family::Oom && now - entry.sent_at < SAME_OOM {
                    return None;
                }
                let repeated = entry.pending.as_ref().map_or(0, |p| p.repeated);
                notice.repeated = repeated + 1;
                entry.pending = Some(notice);
                None
            }
            _ => {
                self.entries.insert(
                    key,
                    Entry {
                        alert: notice.alert,
                        sent_at: now,
                        outstanding: true,
                        pending: None,
                    },
                );
                Some(notice)
            }
        }
    }

    /// The held back failures whose cooldown is over.
    pub fn due(&mut self, now: i64) -> Vec<Notice> {
        let mut due = Vec::new();
        for entry in self.entries.values_mut() {
            if now - entry.sent_at >= self.cooldown
                && let Some(notice) = entry.pending.take()
            {
                entry.sent_at = now;
                entry.outstanding = true;
                due.push(notice);
            }
        }
        // What is over and was told.
        self.entries
            .retain(|_, e| e.outstanding || e.pending.is_some() || now - e.sent_at < self.cooldown);
        due.sort_by_key(|n| (n.slot, n.alert));
        due
    }

    /// When [`Self::due`] has something next.
    pub fn next_due(&self) -> Option<i64> {
        self.entries
            .values()
            .filter(|e| e.pending.is_some())
            .map(|e| e.sent_at + self.cooldown)
            .min()
    }
}

/// ntfy's JSON publishing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Message {
    pub topic: String,
    pub title: String,
    pub message: String,
    pub priority: u8,
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub click: Option<String>,
}

impl Message {
    pub fn new(settings: &Settings, notice: &Notice) -> Self {
        let mut lines = notice.lines.clone();
        let cooldown = crate::state::duration(settings.cooldown);
        match notice.repeated {
            0 => {}
            1 => lines.insert(
                1,
                format!("Once more within {cooldown} of the last notification"),
            ),
            n => lines.insert(
                1,
                format!("{n} times more within {cooldown} of the last notification"),
            ),
        }
        match notice.flapped {
            0 => {}
            1 => lines.insert(1, "It failed once more in between".to_owned()),
            n => lines.insert(1, format!("It failed {n} more times in between")),
        }
        Self {
            topic: settings.topic.clone(),
            title: notice.title.clone(),
            message: lines.join("\n"),
            priority: notice.priority,
            tags: notice.alert.tags(),
            click: settings
                .link
                .as_ref()
                .map(|link| format!("{link}/#/container?id={}", notice.slot)),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("connecting to {0}: {1}")]
    Connect(String, std::io::Error),
    #[error("TLS: {0}")]
    Tls(String),
    #[error("HTTP: {0}")]
    Http(#[from] hyper::Error),
    #[error("request: {0}")]
    Request(#[from] hyper::http::Error),
    #[error("ntfy answered {0}: {1}")]
    Status(StatusCode, String),
    #[error("timed out")]
    Timeout,
}

impl Error {
    /// Whether trying again may help: not when the server refused the message itself.
    fn transient(&self) -> bool {
        match self {
            Self::Status(status, _) => {
                status.is_server_error() || *status == StatusCode::TOO_MANY_REQUESTS
            }
            Self::Request(_) => false,
            _ => true,
        }
    }
}

/// Sends messages to ntfy.
#[derive(Clone)]
pub struct Client {
    server: Server,
    token: Option<String>,
    tls: Option<TlsConnector>,
}

impl Client {
    pub fn new(settings: &Settings) -> Result<Self, Error> {
        let tls = if settings.server.tls {
            let roots = RootCertStore {
                roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
            };
            let mut config = ClientConfig::builder_with_provider(Arc::new(
                rustls::crypto::aws_lc_rs::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .map_err(|e| Error::Tls(e.to_string()))?
            .with_root_certificates(roots)
            .with_no_client_auth();
            config.alpn_protocols = vec![b"http/1.1".to_vec()];
            Some(TlsConnector::from(Arc::new(config)))
        } else {
            None
        };
        Ok(Self {
            server: settings.server.clone(),
            token: settings.token.clone(),
            tls,
        })
    }

    /// One attempt, on a connection of its own.
    pub async fn send(&self, message: &Message) -> Result<(), Error> {
        let body = serde_json::to_vec(message).unwrap_or_default();
        match tokio::time::timeout(TIMEOUT, self.post(body)).await {
            Ok(result) => result,
            Err(_) => Err(Error::Timeout),
        }
    }

    async fn post(&self, body: Vec<u8>) -> Result<(), Error> {
        let server = &self.server;
        let tcp = tokio::net::TcpStream::connect((server.host.as_str(), server.port))
            .await
            .map_err(|e| Error::Connect(server.authority.clone(), e))?;
        let mut request = Request::post(server.path.as_str())
            .header(hyper::header::HOST, server.authority.as_str())
            .header(
                hyper::header::USER_AGENT,
                concat!("contmon/", env!("CARGO_PKG_VERSION")),
            )
            .header(hyper::header::CONTENT_TYPE, "application/json");
        if let Some(token) = &self.token {
            request = request.header(hyper::header::AUTHORIZATION, format!("Bearer {token}"));
        }
        let request = request.body(Full::new(Bytes::from(body)))?;
        let response = if let Some(tls) = &self.tls {
            let name =
                ServerName::try_from(server.host.clone()).map_err(|e| Error::Tls(e.to_string()))?;
            let stream = tls
                .connect(name, tcp)
                .await
                .map_err(|e| Error::Connect(server.authority.clone(), e))?;
            request_on(stream, request).await?
        } else {
            request_on(tcp, request).await?
        };
        let status = response.status();
        if status.is_success() {
            return Ok(());
        }
        let body = http_body_util::Limited::new(response.into_body(), 4096)
            .collect()
            .await
            .map_or_default(|b| String::from_utf8_lossy(&b.to_bytes()).trim().to_owned());
        Err(Error::Status(status, body))
    }
}

async fn request_on<S>(
    stream: S,
    request: Request<Full<Bytes>>,
) -> Result<hyper::Response<hyper::body::Incoming>, Error>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin + 'static,
{
    let (mut sender, connection) =
        hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
    tokio::spawn(async move {
        if let Err(e) = connection.await {
            tracing::debug!(error = %e, "ntfy connection ended");
        }
    });
    Ok(sender.send_request(request).await?)
}

/// Hands alerts to the tasks that coalesce and send them, without waiting.
#[derive(Clone)]
pub struct Notifier {
    pub settings: Arc<Settings>,
    alerts: mpsc::Sender<Notice>,
}

impl Notifier {
    /// Starts the tasks.
    pub fn start(settings: Settings) -> Result<Self, Error> {
        let client = Client::new(&settings)?;
        let settings = Arc::new(settings);
        let (alerts, received) = mpsc::channel(QUEUE);
        let (messages, outgoing) = mpsc::channel(QUEUE);
        tokio::spawn(coalesce(Arc::clone(&settings), received, messages));
        tokio::spawn(deliver(client, outgoing));
        Ok(Self { settings, alerts })
    }

    pub fn send(&self, notice: Notice) {
        if let Err(e) = self.alerts.try_send(notice) {
            tracing::warn!(error = %e, "Dropped a notification: too many waiting");
        }
    }
}

async fn coalesce(
    settings: Arc<Settings>,
    mut alerts: mpsc::Receiver<Notice>,
    messages: mpsc::Sender<Message>,
) {
    let mut limiter = Limiter::new(settings.cooldown);
    let queue = |notice: &Notice| {
        if let Err(e) = messages.try_send(Message::new(&settings, notice)) {
            tracing::warn!(error = %e, title = %notice.title, "Dropped a notification: too many waiting");
        }
    };
    loop {
        let wait = limiter
            .next_due()
            .map(|at| Duration::from_millis(u64::try_from(at - now_ms()).unwrap_or(0)));
        tokio::select! {
            notice = alerts.recv() => {
                let Some(notice) = notice else { return };
                if let Some(notice) = limiter.offer(notice, now_ms()) {
                    queue(&notice);
                }
            }
            () = async {
                match wait {
                    Some(wait) => tokio::time::sleep(wait).await,
                    None => std::future::pending().await,
                }
            } => {
                for notice in limiter.due(now_ms()) {
                    queue(&notice);
                }
            }
        }
    }
}

async fn deliver(client: Client, mut messages: mpsc::Receiver<Message>) {
    while let Some(message) = messages.recv().await {
        let started = tokio::time::Instant::now();
        let mut backoff = Duration::from_secs(2);
        loop {
            match client.send(&message).await {
                Ok(()) => {
                    tracing::debug!(title = %message.title, "Sent a notification");
                    break;
                }
                Err(e) if e.transient() && started.elapsed() + backoff < GIVE_UP_AFTER => {
                    tracing::info!(error = %e, title = %message.title, retry_in = ?backoff, "Sending a notification failed");
                    tokio::time::sleep(backoff).await;
                    backoff = (backoff * 2).min(MAX_BACKOFF);
                }
                Err(e) => {
                    tracing::warn!(error = %e, title = %message.title, "Dropped a notification: it couldn't be sent");
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
