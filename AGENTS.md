When adding dependencies don't edit manifests by hand - use the package managers (`cargo add`, `npm install <pkg>@latest`)
so the latest versions are used.
Commit your changes. Use conventional commits. Split logical changes into individual commits.
Before committing run `mise run check` (formatting, clippy, oxlint, type check, tests, cargo-deny, and that the
generated files are up to date).

Commit messages, code, tests and docs describe bugs and their fixes in general terms: what goes wrong, under which
conditions, and what changed. Never frame them around a particular deployment, server, run or data set, and don't
carry over its details: its addresses, domains, host names, user names or what runs where. Test data uses
documentation addresses (192.0.2.0/24, 198.51.100.0/24, 203.0.113.0/24, 2001:db8::/32) and example domains.

Contmon only reads: it never changes a container, an image or anything else on the Docker host. It must keep
working behind a socket proxy that allows only `GET` of `/_ping`, `/version`, `/info`, `/events`,
`/containers/json`, `/containers/{id}/json` and `/images/{name}/json`.

## Testing with Docker runs in a VM

Don't run test containers on the development machine. `mise run e2e` boots a throwaway VM with Docker and runs the
scenarios there (see `e2e/README.md`). The machine has little free memory: keep the VM at its default size and
don't run more than one.

## Layout

- `src/docker.rs` - a minimal Docker Engine API client (unix socket or TCP), only the read-only calls above.
- `src/model.rs` - what is kept of a container's inspect output: the configuration snapshot and its diff.
- `src/audit.rs` - the configuration checks (non-root, read-only, capabilities, limits, mounts, ...).
- `src/monitor.rs` - follows Docker's events, keeps the state of every tracked container and derives events from
  them (restarts, loops, health, recreations, image and configuration changes).
- `src/db.rs` - storage (SQLite). Migrations are in `migrations/`. After changing a migration or a `query!`, run
  `mise run db:prepare` and commit `.sqlx/`.
- `src/api.rs` - every type of the UI's WebSocket RPC; `src/rpc.rs` runs it, `src/ui.rs` answers the calls.
- `src/web.rs` - the embedded UI.
- `web/` - the React UI. `web/src/api/generated/` is generated from `src/api.rs` by `mise run bindings`
  (`cargo test` does it too); never edit it by hand.
- `e2e/` - the VM and the scenarios run in it.

## Rules

- A change to the protocol changes `api.rs`, then the bindings, then the frontend, in the same commit.
- A change to the configuration updates the README's configuration reference in the same commit.
