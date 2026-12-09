-- Events are listed by time, newest first, and by id among those of the same time, a page after a (ts, id): these
-- serve that for all of them and for one tracked container's. They also serve what the old ones did (removing a
-- container's events, and those older than a time), which they replace.
DROP INDEX events_slot;
DROP INDEX events_ts;
CREATE INDEX events_ts_id ON events (ts, id);
CREATE INDEX events_slot_ts_id ON events (slot_id, ts, id);
