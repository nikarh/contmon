-- Tracked containers: one per Compose service (or container name), through any number of Docker containers.
-- `data` is the JSON of the in-memory state (src/state.rs, Slot).
CREATE TABLE slots (
    id INTEGER PRIMARY KEY NOT NULL,
    key TEXT NOT NULL UNIQUE,
    data TEXT NOT NULL
);

-- Docker containers, kept after they are removed: what ran when, with which image and configuration.
CREATE TABLE containers (
    id TEXT PRIMARY KEY NOT NULL,
    slot_id INTEGER NOT NULL,
    created INTEGER NOT NULL,
    removed INTEGER,
    data TEXT NOT NULL
);
CREATE INDEX containers_slot ON containers (slot_id, created);

-- Images as first seen: updaters remove the old image once a new one runs, along with its digest.
CREATE TABLE images (
    id TEXT PRIMARY KEY NOT NULL,
    data TEXT NOT NULL
);

CREATE TABLE events (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    slot_id INTEGER NOT NULL,
    container TEXT,
    ts INTEGER NOT NULL,
    kind TEXT NOT NULL,
    severity TEXT NOT NULL,
    message TEXT NOT NULL,
    data TEXT NOT NULL
);
CREATE INDEX events_slot ON events (slot_id, id);
CREATE INDEX events_ts ON events (ts);

-- The status timeline: each row is a status from `start` until the slot's next row.
CREATE TABLE spans (
    slot_id INTEGER NOT NULL,
    start INTEGER NOT NULL,
    status TEXT NOT NULL,
    PRIMARY KEY (slot_id, start)
) WITHOUT ROWID;

CREATE TABLE meta (
    key TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
) WITHOUT ROWID;
