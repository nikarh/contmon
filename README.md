# Contmon

Contmon monitors the containers on a Docker host and tells you which ones need attention. It flags restart loops,
failing health checks, crashes and failed one-shot jobs. For every container it keeps a history that survives
recreation: state changes, restarts and their causes, health, image updates and configuration changes. It also grades
how securely each container is configured, and shows all of it in a web UI that works on a phone as well as on a
desktop.

Contmon is read-only. It never changes a container, an image or anything else on the host.

<p>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/status-desktop-dark.webp">
    <img src="docs/screenshots/status-desktop-light.webp" alt="The status page on a desktop" width="68%">
  </picture>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/status-phone-dark.webp">
    <img src="docs/screenshots/status-phone-light.webp" alt="The status page on a phone" width="22%">
  </picture>
</p>

Screenshots of every screen are in [docs/screenshots.md](docs/screenshots.md).

## What it does

### Tracking containers across recreations

Docker gives a container a new ID every time it is recreated. Docker Compose creates the replacement under a
temporary name (`<old id>_<name>`) and renames it afterwards, and image updaters often use a random name. Contmon
therefore identifies a Compose container by its project, service and replica number, and any other container by its
name. When a container is recreated, Contmon treats the new one as the same container and compares it with the one it
replaced.

### Events

Contmon follows Docker's event stream, and compares its state with Docker in full when it connects and every five
minutes after that. From these it records:

- Starts and exits. An exit says whether the container crashed (with its exit code), completed, was stopped on
  request (with the signal) or was killed for running out of memory.
- Automatic restarts by the restart policy, and restart loops. By default a loop is 3 restarts within 10 minutes. A
  loop produces one event when it starts and one when it ends, rather than one per crash, and it carries over when the
  container is recreated.
- Health check changes, with the output of the failing check, and a start whose health check still hasn't passed
  after `health.starting_grace`.
- Image updates. Each one records the reference, ID, digest, version and revision of both the old and the new image,
  and a pin of the old image (`repo@sha256:…`) to roll back to. Contmon keeps the digest from when it first saw the
  image, because image updaters usually delete the old image.
- Configuration changes between the old and the new container, such as the environment, limits, mounts or
  capabilities. Changes that come only from the new image are left out. Changes made with `docker update` are
  recorded too.
- A newer image of a container's tag that has been pulled but isn't running yet.
- Renames, and removals. A removal is reported after a minute if no replacement has appeared.
- What happened while Contmon wasn't running. These events are marked as seen afterwards, and the gap shows as "not
  watched" on the timeline.

### Notifications

Contmon can send push notifications through an [ntfy](https://ntfy.sh) server, your own or a public one. Set
`notify.url` to turn them on. It sends a notification when:

| Alert | Sent when | Priority |
| --- | --- | --- |
| `crash` | A service exits without being asked to (with a non-zero code, or with 0 when it should keep running), is killed by a SIGKILL nobody sent, or a one-shot fails. Restarts that happened while Contmon wasn't watching count too. | high |
| `oom` | A container is killed for running out of memory. | high |
| `loop` | A restart loop starts. | high |
| `unhealthy` | A health check starts failing. The notification includes the check's output. | high |
| `starting` | A container is still starting after `health.starting_grace`, because its health check hasn't passed. | default |
| `loop_ended` | A restart loop ends. | off |
| `healthy` | A container that was unhealthy or slow to start passes its health check. | off |
| `removed` | A service has had no container for a minute. | off |

Each notification is titled with the container's name and what happened, like `web: out of memory`. Its text has
the details: the exit code, the health check's output, the number of restarts in the last day, and the Docker host's
name. When `notify.link` is set, tapping the notification opens the container's page.

A restart loop gives one notification for its first crash and one for the loop, not one per crash. In general each
alert is sent at most once per container within `notify.cooldown`. Repeats within that time are held back and sent
as one notification at the end of it, which says how many there were. A recovery (`healthy`, `loop_ended`) is sent
only for a failure that was notified, so a health check that keeps flapping sends at most two notifications per
cooldown.

Contmon sends a notification only for an event it records for the first time. After a restart it doesn't notify
about failures it already knew of, but it does notify about the ones that happened while it wasn't running. The
monitor never waits for ntfy: notifications are queued, and one that can't be delivered is retried for ten minutes
and then dropped with a warning in the log.

`contmon notify-test` sends a test notification with the configured settings, to check them.

### Health over time

Contmon keeps each container's status as a timeline. The status page shows the last day, week, month or quarter of
every container as a row of bars: green for running, amber for degraded, red for failing, and hatched for time
Contmon wasn't watching. Each row also shows the container's availability over that period.

### Services and one-shots

A one-shot is a container that runs to completion, such as a database migration or a job that prepares a volume. It
is healthy once it has exited with code 0, and a failed run counts as a problem until the next run succeeds. Contmon
treats a container as a one-shot if its restart policy is `no`, if another Compose service waits for it with
`condition: service_completed_successfully`, or if a label says so.

### Configuration audit

Each container gets a grade from A to F. The audit checks whether the container:

- runs as a non-root user and has a read-only root filesystem;
- drops capabilities, adds none of the dangerous ones, and sets `no-new-privileges`;
- keeps seccomp and AppArmor enabled (not `unconfined`);
- doesn't mount the Docker socket, share the host's namespaces, or have a writable bind mount of a system path;
- has memory, CPU and process limits, a restart policy and a health check;
- uses an image pinned to a digest or follows a tag;
- publishes ports or uses devices.

A container's page also lists all of its settings: mounts, ports, networks, resources, environment variables and
labels. Contmon stores only a hash of the environment values a container sets, since they may be secrets.

## Labels

| Label | |
| --- | --- |
| `contmon.role=oneshot` or `contmon.role=service` | Sets whether the container is a one-shot or a service, when Contmon guesses wrong. |
| `contmon.ignore=true` | Contmon doesn't track the container. |
| `contmon.notify=false` | Contmon tracks the container but sends no notifications about it. |

## Configuration

Contmon reads an optional TOML file, given with `--config <file>` or `CONTMON_CONFIG`. Environment variables
override the file. Every setting has a default.

| Setting | Variable | Default | |
| --- | --- | --- | --- |
| `listen` | `CONTMON_LISTEN` | `0.0.0.0:8080` | The address the UI is served on. |
| `database` | `CONTMON_DATABASE` | `/data/contmon.db` | The path of the SQLite database. |
| `docker_host` | `CONTMON_DOCKER_HOST`, `DOCKER_HOST` | `unix:///var/run/docker.sock` | How to reach Docker: `unix:///path` or `tcp://host:port`. |
| `retention` | `CONTMON_RETENTION` | `400d` | How long events and timelines are kept. |
| `log_format` | `CONTMON_LOG_FORMAT` | `text` | `text` or `json`. `RUST_LOG` sets the log levels. |
| `health.loop_restarts` | | `3` | How many automatic restarts make a restart loop… |
| `health.loop_window` | | `10m` | …when they happen within this period. |
| `health.loop_heal` | | `10m` | A loop ends after this long without a restart. |
| `health.starting_grace` | | `5m` | A container still starting after this long (its health check hasn't passed yet) is a problem. |
| `health.archive_after` | | `7d` | Containers removed this long ago are hidden unless you ask for them. The page of a removed container can archive it sooner, when the removal was intended. |

| `notify.url` | `CONTMON_NOTIFY_URL` | | The ntfy server's URL, such as `https://ntfy.example.org` or `http://ntfy`. Notifications are off while it is unset. |
| `notify.topic` | `CONTMON_NOTIFY_TOPIC` | `contmon` | The topic to publish to. |
| `notify.token` | `CONTMON_NOTIFY_TOKEN` | | An ntfy access token, sent as `Authorization: Bearer <token>`. |
| `notify.token_file` | `CONTMON_NOTIFY_TOKEN_FILE` | | A file that holds the token, such as a Docker secret. It is read once at start. `notify.token` takes precedence. |
| `notify.link` | `CONTMON_NOTIFY_LINK` | | Contmon's own URL, such as `https://contmon.example.org`. Notifications then link to the container's page. |
| `notify.cooldown` | `CONTMON_NOTIFY_COOLDOWN` | `10m` | How often the same alert is sent for one container at most. |
| `notify.exclude` | `CONTMON_NOTIFY_EXCLUDE` | | Containers to send no notifications about: their names, or `project/service` for Compose services. The variable takes a comma-separated list. |
| `notify.alerts.<alert>` | `CONTMON_NOTIFY_ALERTS` | see [Notifications](#notifications) | `off`, `on`, or the alert's ntfy priority: `min`, `low`, `default`, `high`, `urgent`, or `1` to `5`. `on` uses the alert's own priority, which is `low` for `healthy` and `loop_ended` and `default` for `removed`. The variable takes a comma-separated list, such as `crash=urgent,healthy=on`, and adds to the file's. |

Durations are written like `90s`, `10m`, `2h` or `7d`.

A configuration file with notifications looks like this:

```toml
[notify]
url = "https://ntfy.example.org"
topic = "contmon"
token_file = "/run/secrets/ntfy-token"
link = "https://contmon.example.org"
exclude = ["playground"]

[notify.alerts]
crash = "urgent"
starting = "off"
healthy = "on"
```

## Docker access

Contmon makes only these requests, all of them `GET`: `/_ping`, `/version`, `/info`, `/events`, `/containers/json`,
`/containers/{id}/json` and `/images/{name}/json`. Access to the Docker socket is root access to the host, so give
Contmon a socket proxy that allows these requests and nothing else. With
[wollomatic/socket-proxy](https://github.com/wollomatic/socket-proxy), the rule is:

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

The UI has no authentication of its own, so put it behind a reverse proxy that provides it. Contmon accepts a
WebSocket only if its `Origin` matches the `Host` or `X-Forwarded-Host` header. The image's `HEALTHCHECK` runs
`contmon healthcheck`.

Images are published to `ghcr.io/nikarh/contmon`. Releases are tagged `X.Y.Z`, `X.Y` and `latest`, and the newest
build of `main` is tagged `main`. Each build of `main` is also tagged `sha-<commit>` and with its version, such as
`0.2.0-dev.205-abc1234`: the number of commits up to it, then the commit (`contmon --version` says
`0.2.0-dev.205+abc1234`; tags can't have `+`). Every tag is for both linux/amd64 and linux/arm64, and comes in two
variants, neither with a shell or anything else of a distribution:

| Tags | |
| --- | --- |
| `latest`, `X.Y.Z`, `X.Y`, `main`, ... | Contmon linked against glibc, with glibc's loader and the few libraries it needs (from Debian), and Debian's record of the `libc6` package they come from, so image scanners see which glibc it is. The default |
| `latest-musl`, `X.Y.Z-musl`, `X.Y-musl`, `main-musl`, ... | The static musl binary alone |

The musl build links [mimalloc](https://github.com/microsoft/mimalloc) in place of musl's allocator, which is slow
and keeps the memory a long-running program frees; Contmon and SQLite both allocate with it. It runs with mimalloc's
defaults, which can be changed with its [environment variables](https://microsoft.github.io/mimalloc/environment.html)
(for example `MIMALLOC_PURGE_DELAY=0` hands freed memory back at once). The glibc build uses glibc's allocator.

### Without Docker

Every [release](https://github.com/nikarh/contmon/releases) includes both builds for x86_64 and aarch64 Linux, the
same as in the images, and the `latest` pre-release has the newest build of `main`:

| File | |
| --- | --- |
| `contmon-x86_64-linux-gnu.tar.gz`, `contmon-aarch64-linux-gnu.tar.gz` | Linked against glibc: needs glibc 2.28 or later (RHEL/Alma/Rocky 8, Debian 10, Ubuntu 18.10 and newer) |
| `contmon-x86_64-linux-musl.tar.gz`, `contmon-aarch64-linux-musl.tar.gz` | Static, with no dependencies; allocates with mimalloc (see above) |

Each archive holds the `contmon` executable, the README, the changelog and the licenses, with no directory around
them, so this extracts just the executable into the current directory:

```sh
curl -fL https://github.com/nikarh/contmon/releases/latest/download/contmon-x86_64-linux-gnu.tar.gz | tar xz contmon
```

Next to each archive is its SBOM, `<archive>.spdx.json` (SPDX), which lists the crates the binary is built from.
`SHA256SUMS.asc` is a signature of the checksums, so you can verify a download:

```sh
base=https://github.com/nikarh/contmon/releases/latest/download
curl -fL -O "$base/contmon-x86_64-linux-gnu.tar.gz" -O "$base/SHA256SUMS" -O "$base/SHA256SUMS.asc"
curl -fL https://raw.githubusercontent.com/nikarh/contmon/main/docs/signing-key.asc | gpg --import
gpg --verify SHA256SUMS.asc SHA256SUMS
sha256sum --check --ignore-missing SHA256SUMS
tar xzf contmon-x86_64-linux-gnu.tar.gz contmon
```

The signing key is "contmon releases", `0713017E40A7EAB192F21513721DD30CD2484D59`.
[docs/releasing.md](docs/releasing.md) describes how releases are made.

### Verifying

Every release file and image is built by the Publish workflow, which signs a
[provenance attestation](https://docs.github.com/en/actions/concepts/security/artifact-attestations) of it (which
workflow built it, from which commit) and one of its SBOM. The GitHub CLI checks them:

```sh
# Built from this repository by its workflow:
gh attestation verify contmon-x86_64-linux-gnu.tar.gz --repo nikarh/contmon
gh attestation verify oci://ghcr.io/nikarh/contmon:latest --repo nikarh/contmon
# The signed SBOM (an image has one for each platform):
gh attestation verify contmon-x86_64-linux-gnu.tar.gz --repo nikarh/contmon \
  --predicate-type https://spdx.dev/Document/v2.3 --format json --jq '.[].verificationResult.statement.predicate'
```

The binary itself lists the crates it is built from
([cargo-auditable](https://github.com/rust-secure-code/cargo-auditable)), so scanners read them from the executable or
the image without the SBOM: `cargo audit bin contmon`, `syft contmon`, `trivy rootfs .`,
`grype ghcr.io/nikarh/contmon:latest`. The glibc image also carries Debian's record of the `libc6` package its
libraries come from, so scanners match glibc against Debian's advisories; the `-musl` image has nothing but the binary.
The images carry BuildKit's SBOM and provenance attestations too:

```sh
docker buildx imagetools inspect ghcr.io/nikarh/contmon:latest --format '{{json .SBOM}}'
docker buildx imagetools inspect ghcr.io/nikarh/contmon:latest --format '{{json .Provenance}}'
```

To list what a release file's SBOM holds:

```sh
jq -r '.packages[] | "\(.name) \(.versionInfo)"' contmon-x86_64-linux-gnu.tar.gz.spdx.json
```

## Development

[mise](https://mise.jdx.dev) installs the tools and runs the tasks; `mise tasks` lists them all. The ones you'll use
most:

- `mise run dev` runs Contmon against this machine's Docker (read-only) and serves the UI with hot reload at
  http://localhost:5173.
- `mise run dev:remote <url>` serves only the UI, with hot reload at http://localhost:5173, on a Contmon running
  elsewhere (its containers, read-only as always). Behind a proxy that signs people in, put a signed-in browser's
  session cookie (`name=value`) in `CONTMON_UI_COOKIE` or `dev/remote-cookie`.
- `mise run check` runs the format checks, clippy, oxlint, the type check, the tests and cargo-deny, and checks that
  the generated files are up to date.
- `mise run e2e` runs the end-to-end scenarios in a VM (see [e2e/README.md](e2e/README.md)).
- `mise run screenshots` retakes the screenshots in `docs/screenshots/` from a demo that runs in the same VM.
- `mise run build` builds the binary, and `mise run docker` builds the image.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.

The binary includes Mozilla's root certificates, through [webpki-roots](https://github.com/rustls/webpki-roots), to
check the certificates of ntfy servers. They are available under the
[Community Data License Agreement – Permissive, Version 2.0](https://cdla.dev/permissive-2-0/).
