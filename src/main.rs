//! Contmon: watches Docker containers (health, restart loops, recreations, image and configuration changes) and
//! keeps their history, with a web UI. It only reads.

mod api;
mod audit;
mod config;
mod db;
mod docker;
mod identity;
mod model;
mod monitor;
mod notify;
mod rpc;
mod state;
mod time;
mod ui;
mod web;

/// The static musl build has mimalloc in place of musl's malloc (libmimalloc-sys's `override`), for Rust and SQLite
/// alike: musl's allocator is slow and keeps the memory a long-running program frees. Named here so that it is linked
/// at all; Rust's system allocator calls malloc, so no `#[global_allocator]` is needed. The glibc build keeps glibc's
/// allocator.
#[cfg(target_env = "musl")]
extern crate libmimalloc_sys as _;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use axum::Router;
use axum::extract::State as AxumState;
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::get;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::config::Config;
use crate::monitor::Shared;
use crate::state::State;

const USAGE: &str = "\
Contmon: watches Docker containers and keeps their history, with a web UI

Usage:
  contmon [--config <file>]     Run (settings: the file, then CONTMON_* environment variables)
  contmon healthcheck           Exit 0 if the Contmon on this machine answers (for HEALTHCHECK)
  contmon notify-test           Send a test notification with the configured settings
  contmon --version
";

fn main() -> ExitCode {
    let mut args = pico_args::Arguments::from_env();
    if args.contains(["-h", "--help"]) {
        let _ = std::io::Write::write_all(&mut std::io::stdout(), USAGE.as_bytes());
        return ExitCode::SUCCESS;
    }
    if args.contains(["-V", "--version"]) {
        let _ = std::io::Write::write_all(
            &mut std::io::stdout(),
            format!("contmon {}\n", env!("CONTMON_VERSION")).as_bytes(),
        );
        return ExitCode::SUCCESS;
    }
    let config_path: Option<PathBuf> = match args.opt_value_from_str("--config") {
        Ok(path) => path,
        Err(e) => return fail(&e.to_string()),
    };
    let command = match args.subcommand() {
        Ok(command) => command,
        Err(e) => return fail(&e.to_string()),
    };
    let rest = args.finish();
    if !rest.is_empty() {
        return fail(&format!("unexpected arguments: {rest:?}"));
    }
    let config = match Config::load(config_path.as_deref()) {
        Ok(config) => config,
        Err(e) => return fail(&e.to_string()),
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => return fail(&e.to_string()),
    };
    match command.as_deref() {
        None => runtime.block_on(run(config)),
        Some("healthcheck") => runtime.block_on(healthcheck(config.listen)),
        Some("notify-test") => runtime.block_on(notify_test(&config)),
        Some(other) => fail(&format!("unknown command {other:?}\n\n{USAGE}")),
    }
}

fn fail(message: &str) -> ExitCode {
    let _ = std::io::Write::write_all(
        &mut std::io::stderr(),
        format!("contmon: {message}\n").as_bytes(),
    );
    ExitCode::FAILURE
}

fn init_logging(format: &str) {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let builder = tracing_subscriber::fmt().with_env_filter(filter);
    if format == "json" {
        builder.json().init();
    } else {
        builder.init();
    }
}

async fn run(config: Config) -> ExitCode {
    init_logging(&config.log_format);
    match serve(config).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!(error = %e, "Stopped");
            ExitCode::FAILURE
        }
    }
}

async fn serve(config: Config) -> Result<(), Box<dyn std::error::Error>> {
    let settings = config.settings()?;
    let retention = config.retention_ms()?;
    let docker = docker::Docker::new(&config.docker_host)?;

    if let Some(dir) = config.database.parent()
        && !dir.as_os_str().is_empty()
    {
        std::fs::create_dir_all(dir)?;
    }
    let notifier = match config.notify.settings()? {
        Some(settings) => {
            tracing::info!(
                server = %settings.server.authority,
                topic = %settings.topic,
                "Sending notifications"
            );
            Some(notify::Notifier::start(settings)?)
        }
        None => None,
    };
    let db = db::Db::open(&config.database).await?;
    let loaded = db.load().await?;
    let mut state = State::new(settings);
    for slot in loaded.slots {
        state.restore_slot(slot);
    }
    for container in loaded.containers {
        state.restore_container(container);
    }
    for image in loaded.images {
        state.images.insert(image.id.clone(), image);
    }
    tracing::info!(
        containers = state.slots.len(),
        database = %config.database.display(),
        "Loaded"
    );
    let shared = Arc::new(Shared::new(state, db, retention, notifier));
    // What happened while Contmon wasn't running is unknown, from when it last was.
    if let Some(heartbeat) = shared
        .db
        .meta("heartbeat")
        .await?
        .and_then(|h| h.parse::<i64>().ok())
    {
        shared.unknown_since(heartbeat).await;
    }

    tokio::spawn(monitor::run(Arc::clone(&shared), docker));

    let app = Router::new()
        .route("/api/ws", get(rpc::upgrade))
        .route("/api/health", get(health))
        .fallback(web::serve)
        .with_state(Arc::clone(&shared));
    let listener = tokio::net::TcpListener::bind(config.listen).await?;
    tracing::info!(listen = %config.listen, docker = %config.docker_host, "Serving the UI");
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown())
        .await?;
    shared
        .db
        .set_meta("heartbeat", &time::now_ms().to_string())
        .await?;
    tracing::info!("Stopped");
    Ok(())
}

async fn shutdown() {
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        () = async {
            match &mut term {
                Some(term) => { term.recv().await; }
                None => std::future::pending::<()>().await,
            }
        } => {}
    }
}

/// Whether Contmon answers, and whether it reaches Docker. The UI asks it before (re)opening its WebSocket.
async fn health(AxumState(shared): AxumState<Arc<Shared>>) -> impl IntoResponse {
    let docker = shared.docker.read().is_ok_and(|d| d.connected);
    (
        StatusCode::OK,
        [(header::CACHE_CONTROL, "no-store")],
        axum::Json(serde_json::json!({ "contmon": true, "docker": docker })),
    )
}

/// `GET /api/health` on the configured port of this machine.
async fn healthcheck(listen: SocketAddr) -> ExitCode {
    let ip = if listen.ip().is_unspecified() {
        std::net::IpAddr::from([127, 0, 0, 1])
    } else {
        listen.ip()
    };
    let check = async {
        let mut stream = tokio::net::TcpStream::connect((ip, listen.port())).await?;
        stream
            .write_all(b"GET /api/health HTTP/1.0\r\nHost: localhost\r\n\r\n")
            .await?;
        let mut response = Vec::new();
        stream.read_to_end(&mut response).await?;
        Ok::<_, std::io::Error>(response)
    };
    match tokio::time::timeout(std::time::Duration::from_secs(5), check).await {
        Ok(Ok(response))
            if response.starts_with(b"HTTP/1.1 200") || response.starts_with(b"HTTP/1.0 200") =>
        {
            ExitCode::SUCCESS
        }
        Ok(Ok(_)) => fail("unexpected answer"),
        Ok(Err(e)) => fail(&e.to_string()),
        Err(_) => fail("timed out"),
    }
}

/// Sends a test message with the configured notification settings.
async fn notify_test(config: &Config) -> ExitCode {
    let settings = match config.notify.settings() {
        Ok(Some(settings)) => settings,
        Ok(None) => return fail("notifications are off: set notify.url (CONTMON_NOTIFY_URL)"),
        Err(e) => return fail(&e.to_string()),
    };
    let client = match notify::Client::new(&settings) {
        Ok(client) => client,
        Err(e) => return fail(&e.to_string()),
    };
    let message = notify::Message {
        topic: settings.topic.clone(),
        title: "Contmon: test notification".into(),
        message: "Contmon's notifications reach this topic.".into(),
        priority: 3,
        tags: vec!["white_check_mark".into(), "test".into()],
        click: settings.link.clone(),
    };
    match client.send(&message).await {
        Ok(()) => {
            let _ = std::io::Write::write_all(
                &mut std::io::stdout(),
                format!(
                    "contmon: sent a test notification to {}, topic {}\n",
                    settings.server.authority, settings.topic
                )
                .as_bytes(),
            );
            ExitCode::SUCCESS
        }
        Err(e) => fail(&e.to_string()),
    }
}
