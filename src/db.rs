//! Storage: SQLite, with the in-memory state ([`crate::state`]) as JSON, and the events and status spans as rows.

use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{QueryBuilder, Row, Sqlite, SqlitePool};

use crate::state::{ImageInfo, Instance, NewEvent, Slot, Status};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("database: {0}")]
    Sqlx(#[from] sqlx::Error),
    #[error("migrating the database: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),
    #[error("JSON: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone)]
pub struct Db {
    pool: SqlitePool,
}

/// A write, with everything it needs: made under the state's lock, done after it is released.
#[derive(Debug, Clone)]
pub enum Write {
    Slot {
        id: i64,
        key: String,
        data: String,
    },
    DeleteSlot(i64),
    Container {
        id: String,
        slot: i64,
        created: i64,
        removed: Option<i64>,
        data: String,
    },
    MoveContainer {
        container: String,
        to: i64,
    },
    Image {
        id: String,
        data: String,
    },
    Event(NewEvent),
    Span {
        slot: i64,
        at: i64,
        status: Status,
    },
}

/// An event as stored.
#[derive(Debug, Clone)]
pub struct EventRow {
    pub id: i64,
    pub slot: i64,
    pub container: Option<String>,
    pub ts: i64,
    pub kind: String,
    pub severity: String,
    pub message: String,
    pub data: String,
}

/// What to list of the events.
#[derive(Debug, Clone, Default)]
pub struct EventQuery {
    pub slot: Option<i64>,
    /// Older than this id.
    pub before: Option<i64>,
    pub limit: i64,
    /// Only these severities (all when empty).
    pub severities: Vec<String>,
    /// Only these kinds (all when empty).
    pub kinds: Vec<String>,
}

pub struct Loaded {
    pub slots: Vec<Slot>,
    pub containers: Vec<Instance>,
    pub images: Vec<ImageInfo>,
}

impl Db {
    pub async fn open(path: &Path) -> Result<Self, Error> {
        let options = SqliteConnectOptions::from_str("sqlite://")?
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(10))
            // Scratch images have no /tmp.
            .pragma("temp_store", "MEMORY")
            // A small cache: the working set is the last days of events.
            .pragma("cache_size", "-4000");
        let pool = SqlitePoolOptions::new()
            .max_connections(2)
            .connect_with(options)
            .await?;
        sqlx::migrate!("./migrations").run(&pool).await?;
        Ok(Self { pool })
    }

    #[cfg(test)]
    pub async fn memory() -> Self {
        let options = SqliteConnectOptions::from_str("sqlite::memory:").unwrap();
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        Self { pool }
    }

    pub async fn load(&self) -> Result<Loaded, Error> {
        let slots = sqlx::query!("SELECT data FROM slots ORDER BY id")
            .fetch_all(&self.pool)
            .await?
            .into_iter()
            .map(|r| serde_json::from_str(&r.data))
            .collect::<Result<_, _>>()?;
        let containers = sqlx::query!("SELECT data FROM containers WHERE removed IS NULL")
            .fetch_all(&self.pool)
            .await?
            .into_iter()
            .map(|r| serde_json::from_str(&r.data))
            .collect::<Result<_, _>>()?;
        let images = sqlx::query!("SELECT data FROM images")
            .fetch_all(&self.pool)
            .await?
            .into_iter()
            .map(|r| serde_json::from_str(&r.data))
            .collect::<Result<_, _>>()?;
        Ok(Loaded {
            slots,
            containers,
            images,
        })
    }

    /// Does the writes in one transaction; returns the events with their ids.
    #[expect(clippy::too_many_lines, reason = "one statement per kind of write")]
    pub async fn write(&self, writes: Vec<Write>) -> Result<Vec<EventRow>, Error> {
        let mut events = Vec::new();
        if writes.is_empty() {
            return Ok(events);
        }
        let mut tx = self.pool.begin().await?;
        for write in writes {
            match write {
                Write::Slot { id, key, data } => {
                    sqlx::query!(
                        "INSERT INTO slots (id, key, data) VALUES (?, ?, ?)
                         ON CONFLICT (id) DO UPDATE SET key = excluded.key, data = excluded.data",
                        id,
                        key,
                        data
                    )
                    .execute(&mut *tx)
                    .await?;
                }
                Write::DeleteSlot(id) => {
                    sqlx::query!("DELETE FROM slots WHERE id = ?", id)
                        .execute(&mut *tx)
                        .await?;
                    sqlx::query!("DELETE FROM events WHERE slot_id = ?", id)
                        .execute(&mut *tx)
                        .await?;
                    sqlx::query!("DELETE FROM spans WHERE slot_id = ?", id)
                        .execute(&mut *tx)
                        .await?;
                }
                Write::Container {
                    id,
                    slot,
                    created,
                    removed,
                    data,
                } => {
                    sqlx::query!(
                        "INSERT INTO containers (id, slot_id, created, removed, data) VALUES (?, ?, ?, ?, ?)
                         ON CONFLICT (id) DO UPDATE SET slot_id = excluded.slot_id, created = excluded.created,
                             removed = excluded.removed, data = excluded.data",
                        id,
                        slot,
                        created,
                        removed,
                        data
                    )
                    .execute(&mut *tx)
                    .await?;
                }
                Write::MoveContainer { container, to } => {
                    sqlx::query!(
                        "UPDATE events SET slot_id = ? WHERE container = ?",
                        to,
                        container
                    )
                    .execute(&mut *tx)
                    .await?;
                    sqlx::query!(
                        "UPDATE containers SET slot_id = ? WHERE id = ?",
                        to,
                        container
                    )
                    .execute(&mut *tx)
                    .await?;
                }
                Write::Image { id, data } => {
                    sqlx::query!(
                        "INSERT INTO images (id, data) VALUES (?, ?)
                         ON CONFLICT (id) DO UPDATE SET data = excluded.data",
                        id,
                        data
                    )
                    .execute(&mut *tx)
                    .await?;
                }
                Write::Event(e) => {
                    let kind = e.kind.as_str();
                    let severity = e.severity.as_str();
                    let data = e.data.to_string();
                    let id = sqlx::query!(
                        "INSERT INTO events (slot_id, container, ts, kind, severity, message, data)
                         VALUES (?, ?, ?, ?, ?, ?, ?) RETURNING id",
                        e.slot,
                        e.container,
                        e.ts,
                        kind,
                        severity,
                        e.message,
                        data
                    )
                    .fetch_one(&mut *tx)
                    .await?
                    .id;
                    events.push(EventRow {
                        id,
                        slot: e.slot,
                        container: e.container,
                        ts: e.ts,
                        kind: kind.to_owned(),
                        severity: severity.to_owned(),
                        message: e.message,
                        data,
                    });
                }
                Write::Span { slot, at, status } => {
                    let status = status.as_str();
                    sqlx::query!(
                        "INSERT OR REPLACE INTO spans (slot_id, start, status) VALUES (?, ?, ?)",
                        slot,
                        at,
                        status
                    )
                    .execute(&mut *tx)
                    .await?;
                }
            }
        }
        tx.commit().await?;
        Ok(events)
    }

    pub async fn events(&self, q: &EventQuery) -> Result<Vec<EventRow>, Error> {
        // Built up: the filters are optional and the lists of any length.
        let mut query = QueryBuilder::<Sqlite>::new(
            "SELECT id, slot_id, container, ts, kind, severity, message, data FROM events WHERE 1 = 1",
        );
        if let Some(slot) = q.slot {
            query.push(" AND slot_id = ").push_bind(slot);
        }
        if let Some(before) = q.before {
            query.push(" AND id < ").push_bind(before);
        }
        for (column, values) in [
            (" AND severity IN (", &q.severities),
            (" AND kind IN (", &q.kinds),
        ] {
            if !values.is_empty() {
                query.push(column);
                let mut list = query.separated(", ");
                for value in values {
                    list.push_bind(value.clone());
                }
                query.push(")");
            }
        }
        query
            .push(" ORDER BY id DESC LIMIT ")
            .push_bind(q.limit.clamp(1, 500));
        let rows = query.build().fetch_all(&self.pool).await?;
        rows.into_iter()
            .map(|r| {
                Ok(EventRow {
                    id: r.try_get("id")?,
                    slot: r.try_get("slot_id")?,
                    container: r.try_get("container")?,
                    ts: r.try_get("ts")?,
                    kind: r.try_get("kind")?,
                    severity: r.try_get("severity")?,
                    message: r.try_get("message")?,
                    data: r.try_get("data")?,
                })
            })
            .collect()
    }

    /// The spans of every slot that overlap `[from, to)`: the last one starting before `from`, and those after.
    pub async fn spans(&self, from: i64, to: i64) -> Result<Vec<(i64, i64, Status)>, Error> {
        let rows = sqlx::query!(
            "SELECT s.slot_id, s.start, s.status FROM spans s
             WHERE s.start < ?2 AND (s.start >= ?1 OR s.start = (
                 SELECT MAX(p.start) FROM spans p WHERE p.slot_id = s.slot_id AND p.start < ?1))
             ORDER BY s.slot_id, s.start",
            from,
            to
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| (r.slot_id, r.start, Status::parse(&r.status)))
            .collect())
    }

    /// The containers a slot has had, newest first.
    pub async fn history(&self, slot: i64, limit: i64) -> Result<Vec<Instance>, Error> {
        sqlx::query!(
            "SELECT data FROM containers WHERE slot_id = ? ORDER BY created DESC LIMIT ?",
            slot,
            limit
        )
        .fetch_all(&self.pool)
        .await?
        .into_iter()
        .map(|r| Ok(serde_json::from_str(&r.data)?))
        .collect()
    }

    pub async fn meta(&self, key: &str) -> Result<Option<String>, Error> {
        Ok(sqlx::query!("SELECT value FROM meta WHERE key = ?", key)
            .fetch_optional(&self.pool)
            .await?
            .map(|r| r.value))
    }

    pub async fn set_meta(&self, key: &str, value: &str) -> Result<(), Error> {
        sqlx::query!(
            "INSERT INTO meta (key, value) VALUES (?, ?) ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            key,
            value
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Forgets events, spans and removed containers older than `before`. A slot keeps its last span, and its newest
    /// removed container (what it last ran).
    pub async fn prune(&self, before: i64) -> Result<u64, Error> {
        let events = sqlx::query!("DELETE FROM events WHERE ts < ?", before)
            .execute(&self.pool)
            .await?
            .rows_affected();
        let spans = sqlx::query!(
            "DELETE FROM spans WHERE start < ?1 AND start < (
                 SELECT MAX(p.start) FROM spans p WHERE p.slot_id = spans.slot_id)",
            before
        )
        .execute(&self.pool)
        .await?
        .rows_affected();
        let containers = sqlx::query!(
            "DELETE FROM containers WHERE removed IS NOT NULL AND removed < ?1 AND created < (
                 SELECT MAX(c.created) FROM containers c WHERE c.slot_id = containers.slot_id)",
            before
        )
        .execute(&self.pool)
        .await?
        .rows_affected();
        Ok(events + spans + containers)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::state::{Kind, Severity};

    fn event(slot: i64, ts: i64, kind: Kind, severity: Severity) -> Write {
        Write::Event(NewEvent {
            slot,
            container: Some("c1".into()),
            ts,
            kind,
            severity,
            message: "m".into(),
            data: json!({}),
        })
    }

    #[tokio::test]
    async fn events_filter_and_page() {
        let db = Db::memory().await;
        let rows = db
            .write(vec![
                event(1, 10, Kind::Started, Severity::Info),
                event(1, 20, Kind::Exited, Severity::Critical),
                event(2, 30, Kind::Health, Severity::Critical),
                event(1, 40, Kind::Started, Severity::Info),
            ])
            .await
            .unwrap();
        assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), [1, 2, 3, 4]);
        let q = |slot, before, severities: &[&str]| EventQuery {
            slot,
            before,
            limit: 2,
            severities: severities.iter().map(|s| (*s).to_owned()).collect(),
            kinds: vec![],
        };
        let ids = |rows: Vec<EventRow>| rows.into_iter().map(|r| r.id).collect::<Vec<_>>();
        assert_eq!(ids(db.events(&q(None, None, &[])).await.unwrap()), [4, 3]);
        assert_eq!(
            ids(db.events(&q(None, Some(3), &[])).await.unwrap()),
            [2, 1]
        );
        assert_eq!(
            ids(db.events(&q(Some(1), None, &[])).await.unwrap()),
            [4, 2]
        );
        assert_eq!(
            ids(db.events(&q(None, None, &["critical"])).await.unwrap()),
            [3, 2]
        );
    }

    #[tokio::test]
    async fn spans_overlapping_a_range() {
        let db = Db::memory().await;
        let span = |slot, at, status| Write::Span { slot, at, status };
        db.write(vec![
            span(1, 0, Status::Running),
            span(1, 50, Status::Failed),
            span(1, 150, Status::Running),
            span(1, 300, Status::Stopped),
            span(2, 120, Status::Running),
        ])
        .await
        .unwrap();
        let spans = db.spans(100, 200).await.unwrap();
        assert_eq!(
            spans,
            [
                (1, 50, Status::Failed),
                (1, 150, Status::Running),
                (2, 120, Status::Running)
            ]
        );
        db.prune(200).await.unwrap();
        assert_eq!(db.spans(0, 1000).await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn moving_a_container_moves_its_events() {
        let db = Db::memory().await;
        db.write(vec![
            event(1, 10, Kind::Created, Severity::Info),
            Write::MoveContainer {
                container: "c1".into(),
                to: 2,
            },
        ])
        .await
        .unwrap();
        let rows = db
            .events(&EventQuery {
                slot: Some(2),
                limit: 10,
                ..EventQuery::default()
            })
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
    }
}
