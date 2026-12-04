use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;

fn settings() -> Settings {
    Settings {
        server: Server::parse("http://ntfy.example.org").unwrap(),
        topic: "alerts".into(),
        token: Some("tk_secret".into()),
        link: Some("https://contmon.example.org".into()),
        cooldown: 10 * 60_000,
        exclude: vec!["noisy".into(), "site/batch".into()],
        priorities: Alert::ALL
            .iter()
            .map(|a| (*a, a.default_priority()))
            .collect(),
    }
}

fn slot(id: i64, name: &str, project: Option<&str>, service: Option<&str>) -> Slot {
    serde_json::from_value(json!({
        "id": id,
        "key": format!("name:{name}"),
        "name": name,
        "project": project,
        "service": service,
        "role": "service",
        "firstSeen": 0,
        "status": "running",
        "statusSince": 0,
        "containers": [],
        "restarts": [],
        "loopRestarts": 0,
        "removalReported": false,
        "instances": 1,
    }))
    .unwrap()
}

fn event<'a>(kind: Kind, severity: Severity, message: &'a str, data: &'a Value) -> Event<'a> {
    Event {
        kind,
        severity,
        message,
        data,
    }
}

#[test]
fn which_events_are_alerts() {
    use Kind as K;
    use Severity as S;
    let cases = [
        (
            K::Exited,
            S::Critical,
            json!({ "exitCode": 1, "oom": false }),
            Some(Alert::Crash),
        ),
        // A service that exited with 0, unasked.
        (
            K::Exited,
            S::Warning,
            json!({ "exitCode": 0, "oom": false }),
            Some(Alert::Crash),
        ),
        (
            K::Exited,
            S::Critical,
            json!({ "exitCode": 137, "oom": true }),
            Some(Alert::Oom),
        ),
        // Stopped on request, a one-shot that completed.
        (
            K::Exited,
            S::Info,
            json!({ "exitCode": 143, "signal": "15" }),
            None,
        ),
        (K::Exited, S::Good, json!({ "exitCode": 0 }), None),
        (
            K::Oom,
            S::Critical,
            json!({ "memory": 0, "more": 0 }),
            Some(Alert::Oom),
        ),
        // A restart comes with its exit; one found afterwards has none.
        (K::Restarted, S::Warning, json!({ "count": 1 }), None),
        (
            K::Restarted,
            S::Warning,
            json!({ "count": 2, "missed": true }),
            Some(Alert::Crash),
        ),
        (
            K::LoopStarted,
            S::Critical,
            json!({ "restarts": 3 }),
            Some(Alert::Loop),
        ),
        (
            K::LoopEnded,
            S::Good,
            json!({ "restarts": 3 }),
            Some(Alert::LoopEnded),
        ),
        (
            K::LoopEnded,
            S::Warning,
            json!({ "restarts": 3 }),
            Some(Alert::LoopEnded),
        ),
        (
            K::Health,
            S::Critical,
            json!({ "status": "unhealthy" }),
            Some(Alert::Unhealthy),
        ),
        (
            K::Health,
            S::Good,
            json!({ "status": "healthy" }),
            Some(Alert::Healthy),
        ),
        (
            K::Health,
            S::Info,
            json!({ "status": "healthy" }),
            Some(Alert::Healthy),
        ),
        (
            K::Health,
            S::Warning,
            json!({ "status": "starting" }),
            Some(Alert::Starting),
        ),
        (K::Removed, S::Warning, Value::Null, Some(Alert::Removed)),
        (K::Removed, S::Info, Value::Null, None),
        (K::Started, S::Info, Value::Null, None),
        (K::ImageUpdated, S::Change, Value::Null, None),
        (K::ConfigChanged, S::Change, Value::Null, None),
        (K::Paused, S::Warning, Value::Null, None),
    ];
    for (kind, severity, data, alert) in cases {
        assert_eq!(
            classify(kind, severity, &data),
            alert,
            "{kind:?} {severity:?} {data}"
        );
    }
}

#[test]
fn notices() {
    let s = settings();
    let mut app = slot(7, "app", Some("site"), Some("app"));
    app.restarts = [1, 2].into();
    let data = json!({ "exitCode": 1, "oom": false, "ran": 300_000 });
    let n = notice(
        &s,
        event(
            Kind::Exited,
            Severity::Critical,
            "Crashed with code 1 after 5m 0s",
            &data,
        ),
        &app,
        None,
        "docker-host",
    )
    .unwrap();
    assert_eq!(n.alert, Alert::Crash);
    assert_eq!(n.title, "app: crashed");
    assert_eq!(
        n.lines,
        [
            "Crashed with code 1 after 5m 0s",
            "2 automatic restarts in the last 24 hours",
            "Host: docker-host"
        ]
    );
    assert_eq!(n.priority, 4);

    let data = json!({ "exitCode": 2 });
    let failed = notice(
        &s,
        event(
            Kind::Exited,
            Severity::Critical,
            "Failed with code 2",
            &data,
        ),
        &slot(8, "migrate", None, None),
        None,
        "",
    )
    .unwrap();
    assert_eq!(failed.title, "migrate: failed");
    assert_eq!(failed.lines, ["Failed with code 2"]);
}

#[test]
fn notices_of_health_checks() {
    let s = settings();
    let app = slot(7, "app", Some("site"), Some("app"));
    // The whole output of a failing health check, cut short.
    let output = format!("connection refused\n{}", "x".repeat(2000));
    let data = json!({ "status": "unhealthy", "output": output });
    let n = notice(
        &s,
        event(
            Kind::Health,
            Severity::Critical,
            "Unhealthy: connection refused",
            &data,
        ),
        &app,
        None,
        "",
    )
    .unwrap();
    assert_eq!(n.title, "app: unhealthy");
    assert_eq!(n.lines.len(), 2);
    assert_eq!(n.lines[1].chars().count(), MAX_OUTPUT + 1);
    assert!(n.lines[1].starts_with("connection refused\nxxx"));
    // One line, in the message already.
    let data = json!({ "status": "unhealthy", "output": "connection refused" });
    let n = notice(
        &s,
        event(
            Kind::Health,
            Severity::Critical,
            "Unhealthy: connection refused",
            &data,
        ),
        &app,
        None,
        "",
    )
    .unwrap();
    assert_eq!(n.lines, ["Unhealthy: connection refused"]);
}

#[test]
fn notices_of_what_was_found_afterwards_or_is_off() {
    let s = settings();
    let app = slot(7, "app", Some("site"), Some("app"));
    // Found afterwards.
    let data = json!({ "exitCode": 3, "missed": true });
    let n = notice(
        &s,
        event(
            Kind::Exited,
            Severity::Critical,
            "Exited with code 3",
            &data,
        ),
        &slot(9, "worker", None, None),
        None,
        "",
    )
    .unwrap();
    assert_eq!(
        n.lines,
        [
            "Exited with code 3",
            "Found afterwards: Contmon wasn't watching when it happened"
        ]
    );

    // Off by default: recoveries.
    let data = json!({ "status": "healthy" });
    let healthy = event(Kind::Health, Severity::Good, "Healthy again", &data);
    assert_eq!(notice(&s, healthy, &app, None, ""), None);
    let mut on = settings();
    on.priorities.insert(Alert::Healthy, Some(2));
    let n = notice(&on, healthy, &app, None, "").unwrap();
    assert!(n.recovers);
    assert_eq!(n.priority, 2);
    // Turned off.
    let mut off = settings();
    off.priorities.insert(Alert::Crash, None);
    let data = json!({ "exitCode": 1 });
    let crash = event(
        Kind::Exited,
        Severity::Critical,
        "Crashed with code 1",
        &data,
    );
    assert_eq!(notice(&off, crash, &app, None, ""), None);
}

#[test]
fn exclusions() {
    let s = settings();
    let data = json!({ "exitCode": 1 });
    let crash = event(
        Kind::Exited,
        Severity::Critical,
        "Crashed with code 1",
        &data,
    );
    // By name, and by Compose project and service.
    assert_eq!(
        notice(&s, crash, &slot(1, "noisy", None, None), None, ""),
        None
    );
    assert_eq!(
        notice(
            &s,
            crash,
            &slot(2, "site-batch-1", Some("site"), Some("batch")),
            None,
            ""
        ),
        None
    );
    // By label.
    let app = slot(3, "app", Some("site"), Some("app"));
    let mut labels = BTreeMap::new();
    assert!(notice(&s, crash, &app, Some(&labels), "").is_some());
    labels.insert("contmon.notify".to_owned(), "true".to_owned());
    assert!(notice(&s, crash, &app, Some(&labels), "").is_some());
    labels.insert("contmon.notify".to_owned(), "false".to_owned());
    assert_eq!(notice(&s, crash, &app, Some(&labels), ""), None);
}

fn notice_of(alert: Alert, slot: i64) -> Notice {
    Notice {
        alert,
        recovers: alert.recovery(),
        slot,
        title: format!("{slot}: {}", alert.what()),
        lines: vec![alert.what().to_owned()],
        priority: 4,
        repeated: 0,
        flapped: 0,
    }
}

const MIN: i64 = 60_000;

/// A crashing service: the first crash at once, the next ones held back; the loop they turn into sums them up.
#[test]
fn a_restart_loop_is_one_notification() {
    let mut l = Limiter::new(10 * MIN);
    assert!(l.offer(notice_of(Alert::Crash, 1), 0).is_some());
    assert_eq!(l.offer(notice_of(Alert::Crash, 1), MIN), None);
    assert_eq!(l.offer(notice_of(Alert::Crash, 1), 2 * MIN), None);
    // Another container isn't held back.
    assert!(l.offer(notice_of(Alert::Crash, 2), 2 * MIN).is_some());
    assert_eq!(l.next_due(), Some(10 * MIN));
    assert!(l.offer(notice_of(Alert::Loop, 1), 2 * MIN).is_some());
    assert_eq!(l.next_due(), None);
    assert_eq!(l.due(20 * MIN), []);
}

#[test]
fn held_back_failures_are_summed_up() {
    let mut l = Limiter::new(10 * MIN);
    assert!(l.offer(notice_of(Alert::Crash, 1), 0).is_some());
    assert_eq!(l.offer(notice_of(Alert::Crash, 1), MIN), None);
    assert_eq!(l.offer(notice_of(Alert::Crash, 1), 2 * MIN), None);
    assert_eq!(l.due(9 * MIN), []);
    let due = l.due(10 * MIN);
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].repeated, 2);
    // The next cooldown starts with the summary.
    assert_eq!(l.offer(notice_of(Alert::Crash, 1), 11 * MIN), None);
    assert_eq!(l.due(20 * MIN).len(), 1);
    assert!(l.offer(notice_of(Alert::Crash, 1), 31 * MIN).is_some());
}

/// A flapping health check: at most a failure and its recovery per cooldown, and the last one says how it is.
#[test]
fn flapping_health_check() {
    let mut l = Limiter::new(10 * MIN);
    assert!(l.offer(notice_of(Alert::Unhealthy, 1), 0).is_some());
    assert!(l.offer(notice_of(Alert::Healthy, 1), MIN).is_some());
    assert_eq!(l.offer(notice_of(Alert::Unhealthy, 1), 2 * MIN), None);
    // Healthy again before anything more was told: nothing to tell.
    assert_eq!(l.offer(notice_of(Alert::Healthy, 1), 3 * MIN), None);
    assert_eq!(l.offer(notice_of(Alert::Unhealthy, 1), 4 * MIN), None);
    // Still failing at the end of the cooldown: told.
    let due = l.due(10 * MIN);
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].alert, Alert::Unhealthy);
    // Failing again within the next cooldown, then recovered: the recovery says it failed in between.
    assert_eq!(l.offer(notice_of(Alert::Unhealthy, 1), 12 * MIN), None);
    let healthy = l.offer(notice_of(Alert::Healthy, 1), 13 * MIN).unwrap();
    assert_eq!(healthy.flapped, 1);
    assert_eq!(l.due(30 * MIN), []);
}

#[test]
fn recoveries_of_what_was_told() {
    let mut l = Limiter::new(10 * MIN);
    // A passed health check after a normal start isn't news; a recovery the event vouches for is, even when the
    // failure was told before Contmon restarted.
    let mut healthy = notice_of(Alert::Healthy, 1);
    healthy.recovers = false;
    assert_eq!(l.offer(healthy.clone(), 0), None);
    assert!(l.offer(notice_of(Alert::Healthy, 1), 0).is_some());
    // Healthy after a start that took too long: told.
    assert!(l.offer(notice_of(Alert::Starting, 2), 0).is_some());
    let mut healthy = notice_of(Alert::Healthy, 2);
    healthy.recovers = false;
    assert!(l.offer(healthy.clone(), MIN).is_some());
    assert_eq!(l.offer(healthy, 2 * MIN), None);
    // Unhealthy after a start that took too long is news of its own.
    assert!(l.offer(notice_of(Alert::Starting, 4), 0).is_some());
    assert!(l.offer(notice_of(Alert::Unhealthy, 4), MIN).is_some());
    // A loop's end.
    assert!(l.offer(notice_of(Alert::Loop, 3), 0).is_some());
    assert!(l.offer(notice_of(Alert::LoopEnded, 3), 30 * MIN).is_some());
}

/// Docker's OOM event and the exit it causes are one notification.
#[test]
fn an_oom_kill_is_one_notification() {
    let mut l = Limiter::new(10 * MIN);
    assert!(l.offer(notice_of(Alert::Oom, 1), 0).is_some());
    assert_eq!(l.offer(notice_of(Alert::Oom, 1), 1000), None);
    assert_eq!(l.next_due(), None);
    // Another one later in the cooldown is held back.
    assert_eq!(l.offer(notice_of(Alert::Oom, 1), 5 * MIN), None);
    assert_eq!(l.due(10 * MIN).len(), 1);
}

#[test]
fn messages() {
    let s = settings();
    let mut n = notice_of(Alert::Crash, 7);
    n.title = "app: crashed".into();
    n.lines = vec!["Crashed with code 1".into(), "Host: docker-host".into()];
    n.repeated = 2;
    let m = Message::new(&s, &n);
    assert_eq!(
        serde_json::to_value(&m).unwrap(),
        json!({
            "topic": "alerts",
            "title": "app: crashed",
            "message": "Crashed with code 1\n2 times more within 10m 0s of the last notification\nHost: docker-host",
            "priority": 4,
            "tags": ["boom", "crash"],
            "click": "https://contmon.example.org/#/container?id=7",
        })
    );
    let mut s = settings();
    s.link = None;
    assert!(
        !serde_json::to_value(Message::new(&s, &n))
            .unwrap()
            .as_object()
            .unwrap()
            .contains_key("click")
    );
}

#[test]
fn servers() {
    let s = Server::parse("http://ntfy").unwrap();
    assert_eq!(
        s,
        Server {
            tls: false,
            host: "ntfy".into(),
            port: 80,
            authority: "ntfy".into(),
            path: "/".into(),
        }
    );
    let s = Server::parse("https://ntfy.example.org/").unwrap();
    assert!(s.tls);
    assert_eq!(
        (s.host.as_str(), s.port, s.path.as_str()),
        ("ntfy.example.org", 443, "/")
    );
    let s = Server::parse("http://[2001:db8::1]:8080/ntfy").unwrap();
    assert_eq!(
        (
            s.host.as_str(),
            s.port,
            s.authority.as_str(),
            s.path.as_str()
        ),
        ("2001:db8::1", 8080, "[2001:db8::1]:8080", "/ntfy")
    );
    for bad in [
        "ntfy.example.org",
        "ftp://ntfy.example.org",
        "https://user:pass@ntfy.example.org",
        "https://ntfy.example.org/?x=1",
        "",
    ] {
        assert_eq!(Server::parse(bad), None, "{bad}");
    }
}

#[test]
fn levels() {
    assert_eq!(parse_level("off", Alert::Crash), Ok(None));
    assert_eq!(parse_level("on", Alert::Crash), Ok(Some(4)));
    assert_eq!(parse_level("on", Alert::Healthy), Ok(Some(2)));
    assert_eq!(parse_level("Urgent", Alert::Healthy), Ok(Some(5)));
    assert_eq!(parse_level("1", Alert::Crash), Ok(Some(1)));
    assert_eq!(parse_level("6", Alert::Crash), Err(BadLevel));
    assert_eq!(parse_level("loud", Alert::Crash), Err(BadLevel));
}

/// One request read off a connection: its head and its body.
async fn read_request(stream: &mut tokio::net::TcpStream) -> (String, String) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let n = stream.read(&mut chunk).await.unwrap();
        assert!(n > 0, "the connection closed early");
        buf.extend_from_slice(&chunk[..n]);
        let text = String::from_utf8_lossy(&buf).into_owned();
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let length = head
                .lines()
                .find_map(|l| {
                    let (name, value) = l.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().unwrap())
                })
                .unwrap_or(0);
            if body.len() >= length {
                return (head.to_owned(), body.to_owned());
            }
        }
    }
}

/// A server that answers one request with `answer` and hands it over.
async fn serve_once(answer: &'static str) -> (Server, tokio::task::JoinHandle<(String, String)>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let task = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let request = read_request(&mut stream).await;
        stream.write_all(answer.as_bytes()).await.unwrap();
        stream.shutdown().await.unwrap();
        request
    });
    (
        Server::parse(&format!("http://127.0.0.1:{port}")).unwrap(),
        task,
    )
}

#[tokio::test]
async fn publishes_as_json() {
    let (server, request) = serve_once("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}").await;
    let mut s = settings();
    s.server = server;
    let client = Client::new(&s).unwrap();
    let mut n = notice_of(Alert::Oom, 3);
    n.title = "app: out of memory".into();
    n.lines = vec!["Killed: out of memory".into()];
    client.send(&Message::new(&s, &n)).await.unwrap();
    let (head, body) = request.await.unwrap();
    let mut lines = head.lines();
    assert_eq!(lines.next(), Some("POST / HTTP/1.1"));
    let headers: BTreeMap<String, String> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.to_ascii_lowercase(), v.trim().to_owned()))
        .collect();
    assert_eq!(headers["authorization"], "Bearer tk_secret");
    assert_eq!(headers["content-type"], "application/json");
    assert!(headers["host"].starts_with("127.0.0.1:"));
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap(),
        json!({
            "topic": "alerts",
            "title": "app: out of memory",
            "message": "Killed: out of memory",
            "priority": 4,
            "tags": ["skull", "oom"],
            "click": "https://contmon.example.org/#/container?id=3",
        })
    );
}

#[tokio::test]
async fn without_a_token_and_behind_a_path() {
    let (server, request) = serve_once("HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n").await;
    let mut s = settings();
    s.server = Server {
        path: "/ntfy".into(),
        ..server
    };
    s.token = None;
    let client = Client::new(&s).unwrap();
    client
        .send(&Message::new(&s, &notice_of(Alert::Crash, 1)))
        .await
        .unwrap();
    let (head, _) = request.await.unwrap();
    assert!(head.starts_with("POST /ntfy HTTP/1.1"), "{head}");
    assert!(
        !head.to_ascii_lowercase().contains("authorization"),
        "{head}"
    );
}

#[tokio::test]
async fn refusals_are_not_retried() {
    let (server, _request) =
        serve_once("HTTP/1.1 403 Forbidden\r\nContent-Length: 15\r\n\r\n{\"code\":40301}\n").await;
    let mut s = settings();
    s.server = server;
    let e = Client::new(&s)
        .unwrap()
        .send(&Message::new(&s, &notice_of(Alert::Crash, 1)))
        .await
        .unwrap_err();
    assert!(
        matches!(e, Error::Status(StatusCode::FORBIDDEN, ref body) if body == "{\"code\":40301}")
    );
    assert!(!e.transient());
    assert!(Error::Status(StatusCode::BAD_GATEWAY, String::new()).transient());
    assert!(Error::Status(StatusCode::TOO_MANY_REQUESTS, String::new()).transient());
    assert!(Error::Timeout.transient());
}

#[test]
fn tls_client() {
    let mut s = settings();
    s.server = Server::parse("https://ntfy.example.org").unwrap();
    assert!(Client::new(&s).unwrap().tls.is_some());
}
