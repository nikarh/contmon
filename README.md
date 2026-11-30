# contmon

contmon watches the containers of a Docker host and tells whether they are healthy: no restart loops, no failing
health checks, no crashes, no failed one-shots. It keeps the history of each container across its recreations
(state changes, restarts and why, health, image updates with what to go back to, configuration changes), audits how
each one is configured, and shows it all in a web UI that works on a phone. It only reads: it never changes a
container.

## What it does

**One container, however often it's recreated.** Docker Compose recreates a container under a temporary name
(`<old id>_<name>`), image updaters under a random one, and Docker gives each a new id. contmon tracks a Compose
container by its project and service (and replica number), any other one by its name: a recreation is the same
container with a new Docker container, compared with the one before it.

**Events.** From Docker's events, and a full comparison when it connects and every five minutes, contmon derives:

- starts, exits (crashed with code N, completed, stopped on request with the signal, killed for memory);
- automatic restarts by the restart policy, and **restart loops** (3 restarts in 10 minutes by default): one event
  when it starts and one when it is over, not one per crash, carried across recreations;
- health check changes, with the failing check's output;
- **image updates**: the old and the new image's reference, id, digest, version and revision, and a *pin* of the old
  one (`repo@sha256:…`) to go back to. The digest is kept from when the image was first seen, since updaters remove
  the old image;
- **configuration changes** between the old and the new container (environment, limits, mounts, capabilities, …),
  leaving out what only the new image changed; `docker update` too;
- a newer image of the tag a container follows pulled but not running yet;
- removals (reported after a minute without a replacement), renames;
- what happened while contmon wasn't watching, marked as such; that time is "not watched" on the timeline.

**Health over time.** Each container's status is kept as a timeline: the status page shows every container's last
day, week, month or quarter as a bar of buckets (green running, amber degraded, red failing, hatched not watched),
with its availability.

**Services and one-shots.** A one-shot (a migration, a volume's setup) is fine once it exited with 0; a failed run is
a problem until the next one succeeds. A container is a one-shot when its restart policy is `no`, when another
Compose service waits for it with `condition: service_completed_successfully`, or when labeled so.

**Configuration audit.** Per container, with a grade from A to F: runs as a non-root user, read-only root filesystem,
capabilities dropped (and none of the dangerous added), `no-new-privileges`, no seccomp/AppArmor `unconfined`, no
Docker socket, no host namespaces, no writable bind mount of a system path, memory limit, CPU and process limits,
restart policy, health check, image pinned or following a tag, published ports, devices. The page of a container
lists every setting: mounts, ports, networks, resources, environment (values the container sets are kept only as a
hash: they may be secrets), labels.

## Labels

| Label | |
| --- | --- |
| `contmon.role=oneshot` / `service` | One-shot or service, when the guess is wrong. `healthmon.role=task` is read as `oneshot`. |
| `contmon.ignore=true` | Not tracked. |

## Configuration

A TOML file (`--config <file>` or `CONTMON_CONFIG`), then environment variables, which win. Everything is optional.

| Setting | Variable | Default | |
| --- | --- | --- | --- |
| `listen` | `CONTMON_LISTEN` | `0.0.0.0:8080` | Where the UI is served. |
| `database` | `CONTMON_DATABASE` | `/data/contmon.db` | The SQLite database. |
| `docker_host` | `CONTMON_DOCKER_HOST`, `DOCKER_HOST` | `unix:///var/run/docker.sock` | `unix:///path` or `tcp://host:port`. |
| `retention` | `CONTMON_RETENTION` | `400d` | How long events and the timeline are kept. |
| `log_format` | `CONTMON_LOG_FORMAT` | `text` | `text` or `json`. `RUST_LOG` sets the levels. |
| `health.loop_restarts` | | `3` | This many automatic restarts… |
| `health.loop_window` | | `10m` | …within this long are a restart loop. |
| `health.loop_heal` | | `10m` | A loop is over after this long without a restart. |
| `health.starting_grace` | | `5m` | Still starting (health check not passed) after this long is a problem. |
| `health.archive_after` | | `7d` | Containers removed this long ago are hidden (still shown on request). |

Durations are `90s`, `10m`, `2h`, `7d`.

## Docker access

contmon makes only these requests, all `GET`: `/_ping`, `/version`, `/info`, `/events`, `/containers/json`,
`/containers/{id}/json` and `/images/{name}/json`. Give it a socket proxy that allows those and nothing else rather
than the Docker socket itself, which is root on the host. With
[wollomatic/socket-proxy](https://github.com/wollomatic/socket-proxy):

```yaml
SP_ALLOW_GET: '(/v1\.[0-9]+)?(/_ping|/version|/info|/events|/containers/json|/containers/[a-zA-Z0-9][a-zA-Z0-9_.-]*/json|/images/.+/json)'
```

## Docker Compose

```yaml
services:
  socket-proxy:
    image: ghcr.io/wollomatic/socket-proxy:1.13.2
    restart: unless-stopped
    user: "65534:${DOCKER_GID}"          # the group of /var/run/docker.sock
    network_mode: none
    read_only: true
    cap_drop: [ALL]
    security_opt: [no-new-privileges:true]
    environment:
      SP_SOCKETPATH: /var/run/docker.sock
      SP_PROXYSOCKETENDPOINT: /run/proxy/docker.sock
      SP_PROXYSOCKETENDPOINTFILEMODE: "0660"
      SP_ALLOWHEALTHCHECK: "true"
      SP_ALLOW_GET: '(/v1\.[0-9]+)?(/_ping|/version|/info|/events|/containers/json|/containers/[a-zA-Z0-9][a-zA-Z0-9_.-]*/json|/images/.+/json)'
    volumes:
      - /var/run/docker.sock:/var/run/docker.sock:ro
      - proxy-run:/run/proxy             # owned by 65534 (chown it once, e.g. from a one-shot)
    healthcheck:
      test: ["CMD", "/healthcheck"]

  contmon:
    image: ghcr.io/nikarh/contmon:latest
    restart: unless-stopped
    user: "65534:65534"                  # any uid:gid that can use the proxy's socket
    read_only: true                      # it writes only its database, in /data
    cap_drop: [ALL]                      # it needs no capability
    security_opt: [no-new-privileges:true]
    environment:
      CONTMON_DOCKER_HOST: unix:///run/proxy/docker.sock
      TZ: Etc/UTC
    volumes:
      - proxy-run:/run/proxy
      - contmon-data:/data               # a new named volume is writable by any uid (the image's /data is 1777)
    ports:
      - "127.0.0.1:8080:8080"            # or behind a reverse proxy with authentication: the UI has none
    deploy:
      resources:
        limits:
          memory: 64M                    # a few MiB are used
    depends_on:
      socket-proxy:
        condition: service_healthy

volumes:
  proxy-run:
  contmon-data:
```

The UI has no authentication of its own: put it behind a reverse proxy that has (it checks that a WebSocket's
`Origin` matches its `Host` or `X-Forwarded-Host`). The image's `HEALTHCHECK` runs `contmon healthcheck`.

The image is `ghcr.io/nikarh/contmon`: `X.Y.Z`, `X.Y` and `latest` for releases, `main` (and `sha-<commit>`) for the
newest build of `main`.

### Without Docker

Every [release](https://github.com/nikarh/contmon/releases) has the static binary for x86_64 Linux (no dependencies),
and the `latest` pre-release has the newest build of `main`. `SHA256SUMS.asc` signs the checksums of the files:

```sh
base=https://github.com/nikarh/contmon/releases/latest/download
curl -fL -O "$base/contmon-x86_64-unknown-linux-musl" -O "$base/SHA256SUMS" -O "$base/SHA256SUMS.asc"
curl -fL https://raw.githubusercontent.com/nikarh/contmon/main/docs/signing-key.asc | gpg --import
gpg --verify SHA256SUMS.asc SHA256SUMS
sha256sum --check --ignore-missing SHA256SUMS
```

The signing key is "contmon releases", `0713017E40A7EAB192F21513721DD30CD2484D59`. How releases are made:
[docs/releasing.md](docs/releasing.md).

## Coming from healthmon

`contmon import-healthmon <healthmon.db> [--existing <file>]` replays healthmon's history into a new database (the
configured one, which must be empty), through the same logic that follows Docker, so that restarts, loops, stops,
OOM kills and image updates come out as contmon reports them, not as healthmon did. healthmon kept no health checks
and no removals: there is no health history, and a container is taken as removed when a newer one of its service
appeared (or after its last event, for the last one). `--existing` lists the containers there are now, one per line,
which tells which of the others are gone and the Compose identity of those healthmon didn't record:

```sh
docker ps -aq --no-trunc | xargs docker inspect --format \
  '{{.Id}} {{.Name}} {{index .Config.Labels "com.docker.compose.project"}} {{index .Config.Labels "com.docker.compose.service"}} {{.HostConfig.RestartPolicy.Name}}' \
  > existing.txt
CONTMON_DATABASE=contmon.db contmon import-healthmon healthmon.db --existing existing.txt
```

The imported containers' configuration is made up from what healthmon knew; the first time contmon reaches Docker it
takes the real one, without reporting the difference as a change.

## Development

[mise](https://mise.jdx.dev) installs the tools and runs the tasks (`mise tasks` lists them):

- `mise run dev`: contmon against this machine's Docker (read only) and the UI with hot reload at
  http://localhost:5173.
- `mise run check`: formatting, clippy, oxlint, the type check, tests, cargo-deny, generated files up to date.
- `mise run e2e`: the end-to-end scenarios in a VM (see [e2e/README.md](e2e/README.md)).
- `mise run build`, `mise run docker`.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.
