#!/usr/bin/env bash
# The end-to-end scenarios: runs in the VM as root (e2e/run.sh copies everything to /opt/contmon). Contmon runs as
# its image, read-only, without capabilities, behind a socket proxy that allows only the calls it makes; the
# containers it watches are a Compose project (compose/site.yaml) and a few plain ones, driven through what Docker,
# Compose and an image updater do, while the checks read what Contmon says through its RPC.
set -euo pipefail
cd /opt/contmon

RPC="python3 /opt/contmon/rpc.py"
SITE=(docker compose -f compose/site.yaml)
MONITORING=(docker compose -f compose/monitoring.yaml)
export DOCKER_GID
DOCKER_GID=$(getent group docker | cut -d: -f3)

started=$(date +%s%3N)
log() { LC_ALL=C printf '[scenarios %6.1fs] %s\n' "$(($(date +%s%3N) - started))e-3" "$*" >&2; }
passed=0

# Until a command succeeds, at most <seconds>.
wait_until() { # <seconds> <command...>
  local deadline=$((SECONDS + $1))
  shift
  until "$@" >/dev/null 2>&1; do
    ((SECONDS < deadline)) || return 1
    sleep 0.5
  done
}

check() { # <what> <seconds> <command...>
  local what=$1 seconds=$2
  shift 2
  if wait_until "${seconds}" "$@"; then
    passed=$((passed + 1))
    log "ok: ${what}"
  else
    log "FAILED: ${what}"
    log "the containers:"
    ${RPC} containers.list | jq -c '.[] | {name, status, condition, issues: [.issues[].title]}' >&2 || true
    log "Contmon's log:"
    docker logs --tail 40 contmon >&2 || true
    exit 1
  fi
}

containers() { ${RPC} containers.list; }
row() { containers | jq -c --arg n "$1" '.[] | select(.name == $n)'; }
# Whether a tracked container's row matches a jq condition.
is() { # <name> <jq condition>
  row "$1" | jq -e "$2"
}
events_of() { # <name>
  local id
  id=$(row "$1" | jq -r .id)
  [[ -n "${id}" ]] || return 1
  ${RPC} events.list "{\"container\":${id},\"limit\":200}" | jq -c '.events[]'
}
# Whether a tracked container has an event of a kind, matching a jq condition.
has_event() { # <name> <kind> [jq condition]
  events_of "$1" | jq -e -s --arg k "$2" "map(select(.kind == \$k) | select(${3:-true})) | length > 0"
}
count_events() { # <name> <kind>
  events_of "$1" | jq -s --arg k "$2" 'map(select(.kind == $k)) | length'
}
# The notifications the stand-in for ntfy took, one JSON object a line.
NOTIFICATIONS=/tmp/contmon-e2e-ntfy.jsonl
notifications() { cat "${NOTIFICATIONS}" 2>/dev/null || true; }
# How many notifications have a title matching a regex.
count_notifications() { # <title regex>
  notifications | jq -s --arg t "$1" 'map(select(.title | test($t))) | length'
}
# For the checks that run in a shell of their own.
export RPC NOTIFICATIONS
export -f containers row is events_of has_event count_events notifications count_notifications

# Points a tag of a registry's repository at the manifest of another tag.
retag() { # <registry> <repository> <from> <to>
  local accept="application/vnd.oci.image.index.v1+json,application/vnd.oci.image.manifest.v1+json"
  accept+=",application/vnd.docker.distribution.manifest.list.v2+json,application/vnd.docker.distribution.manifest.v2+json"
  local manifest type
  manifest=$(mktemp)
  type=$(curl -fsS -H "Accept: ${accept}" -o "${manifest}" -w '%{content_type}' "http://$1/v2/$2/manifests/$3")
  curl -fsS -X PUT -H "Content-Type: ${type}" --data-binary "@${manifest}" "http://$1/v2/$2/manifests/$4" >/dev/null
  rm -f "${manifest}"
}

log "cleaning up"
"${SITE[@]}" down --remove-orphans -t 1 >/dev/null 2>&1 || true
"${MONITORING[@]}" down -v --remove-orphans -t 1 >/dev/null 2>&1 || true
docker rm -f registry plain newcomer >/dev/null 2>&1 || true
docker image rm -f e2e/app:latest localhost:5000/e2e/svc:latest >/dev/null 2>&1 || true

log "building images"
docker build -q -t contmon:e2e -f compose/contmon.Dockerfile . >/dev/null
docker build -q -t e2e/app:latest --build-arg VERSION=1 -f compose/app.Dockerfile compose >/dev/null
docker run -d --name registry --label contmon.ignore=true -p 127.0.0.1:5000:5000 registry:3 >/dev/null
wait_until 30 curl -fsS http://127.0.0.1:5000/v2/
docker build -q -t localhost:5000/e2e/svc:latest --build-arg VERSION=1 -f compose/app.Dockerfile compose >/dev/null
docker push -q localhost:5000/e2e/svc:latest >/dev/null

log "starting a stand-in for ntfy"
pkill -f /opt/contmon/ntfy.py 2>/dev/null || true
rm -f "${NOTIFICATIONS}"
python3 /opt/contmon/ntfy.py 8099 "${NOTIFICATIONS}" &
ntfy_pid=$!
trap 'kill ${ntfy_pid} 2>/dev/null || true' EXIT
export CONTMON_NOTIFY_URL=http://host.docker.internal:8099 CONTMON_NOTIFY_TOKEN=tk_e2e
export CONTMON_NOTIFY_LINK=https://contmon.example.org

log "starting Contmon behind the socket proxy"
"${MONITORING[@]}" up -d --quiet-pull 2>/dev/null
check "Contmon answers and follows Docker" 60 bash -c "curl -fsS http://127.0.0.1:8080/api/health | jq -e .docker"
check "Contmon runs as nobody, read-only, without capabilities" 5 \
  bash -c "docker inspect contmon | jq -e '.[0] | .Config.User == \"65534:65534\" and .HostConfig.ReadonlyRootfs and .HostConfig.CapDrop == [\"ALL\"]'"
check "contmon's own row" 10 is contmon '.status == "running" and .role == "service"'
check "the UI is served" 5 bash -c "curl -fsS http://127.0.0.1:8080/ | grep -q '<div id=\"root\">'"

log "starting the site"
CRASH=1 "${SITE[@]}" up -d --quiet-pull 2>/dev/null
check "a one-shot completes" 30 is init '.role == "oneshot" and .status == "completed" and .condition == "ok"'
check "a healthy service" 30 is web '.status == "running" and .health == "healthy" and .condition == "ok"'
check "a hardened service gets an A" 5 is web '.grade == "A"'
check "a careless one doesn't" 5 is flaky '.grade != "A" and .grade != null'
check "the ignored container isn't tracked" 5 bash -c "! containers | jq -e '.[] | select(.name == \"registry\")'"

log "restart loop"
check "the crasher restarts" 30 has_event crasher restarted
check "and loops" 60 is crasher '.status == "looping" and .condition == "critical"'
check "with one loop event" 5 bash -c "[ \"\$(count_events crasher loopStarted)\" = 1 ]"
check "crashes while looping aren't events of their own" 5 bash -c "[ \"\$(count_events crasher exited)\" -le 3 ]"
log "fixing it: recreated with another environment"
CRASH=0 "${SITE[@]}" up -d crasher 2>/dev/null
check "the environment change is a configuration change" 30 has_event crasher configChanged '.data.changes | map(.path) | index("env.CRASH")'
check "the loop ends once it stays up" 90 has_event crasher loopEnded '.severity == "good"'
check "and it's running" 5 is crasher '.status == "running" and .loopSince == null'
check "one notification of the loop" 5 bash -c "[ \"\$(count_notifications '^crasher: restart loop$')\" = 1 ]"
check "and one of its first crash, not one per crash" 5 bash -c "[ \"\$(count_notifications '^crasher: crashed$')\" = 1 ]"
check "sent with the token, a priority and a link to its page" 5 bash -c "
  notifications | jq -e -s --argjson id \$(row crasher | jq .id) 'map(select(.title == \"crasher: restart loop\"))[0] |
    .authorization == \"Bearer tk_e2e\" and .topic == \"contmon\" and .priority == 4 and .path == \"/\" and
    .click == \"https://contmon.example.org/#/container?id=\(\$id)\"'"

log "health checks"
docker exec flaky rm /tmp/ok
check "unhealthy" 30 is flaky '.status == "unhealthy" and .condition == "critical"'
check "with the check's failure" 5 has_event flaky health '.severity == "critical"'
check "a notification of it" 10 bash -c "[ \"\$(count_notifications '^flaky: unhealthy$')\" = 1 ]"
docker exec flaky touch /tmp/ok
check "healthy again" 30 has_event flaky health '.severity == "good"'
check "and fine" 5 is flaky '.status == "running"'

log "out of memory"
check "the OOM kill" 60 is oomer '.status == "failed" and .condition == "critical"'
# Docker misses the OOM kill now and then when the container exits right after it: a SIGKILL nobody asked for is
# reported as a likely one.
check "is reported as such" 5 has_event oomer exited '.message | test("out of memory")'
check "a notification of it" 10 bash -c "[ \"\$(count_notifications '^oomer: (out of memory|killed)$')\" -ge 1 ]"

log "image update by Compose"
docker build -q -t e2e/app:latest --build-arg VERSION=2 -f compose/app.Dockerfile compose >/dev/null
check "a newer image of its tag is noticed" 60 is web '.updateAvailable.version == "2"'
old_web_image=$(row web | jq -r .image.id)
"${SITE[@]}" up -d web 2>/dev/null
# Pinned by the image's digest (containerd's image store has one for local builds too), or else its id.
check "the recreation with the new image" 30 has_event web imageUpdated ".data.old.id == \"${old_web_image}\" and .data.new.version == \"2\" and (.data.old.pin | startswith(\"e2e/app@sha256:\") or . == \"${old_web_image}\")"
check "the image's own environment isn't a configuration change" 5 bash -c "[ \"\$(count_events web configChanged)\" = 0 ]"
check "no longer pending, healthy" 30 is web '.updateAvailable == null and .status == "running" and .health == "healthy"'
check "one tracked web, its old container in the history" 5 bash -c "
  [ \"\$(containers | jq '[.[] | select(.name == \"web\")] | length')\" = 1 ] &&
  ${RPC} container.get \"{\\\"id\\\":\$(row web | jq .id)}\" | jq -e '.history | length == 2'"

log "image update by an updater"
old_digest=$(docker image inspect localhost:5000/e2e/svc:latest | jq -r '.[0].RepoDigests[0]')
# The new version only in the registry, as an upstream release: pushed under another tag, then made `latest` there
# (the local `latest` stays the image the container runs).
docker build -q -t localhost:5000/e2e/svc:v2 --build-arg VERSION=2 -f compose/app.Dockerfile compose >/dev/null
docker push -q localhost:5000/e2e/svc:v2 >/dev/null
docker image rm localhost:5000/e2e/svc:v2 >/dev/null
retag localhost:5000 e2e/svc v2 latest
# The updater finds it, pulls it, recreates the container and removes the old image.
docker run --rm --name watchtower --label contmon.ignore=true --network host \
  -v /var/run/docker.sock:/var/run/docker.sock ghcr.io/nicholas-fedor/watchtower:1.17.1 \
  --run-once --cleanup updated >/dev/null 2>&1
check "the update, with a pin of the old image's digest" 60 has_event updated imageUpdated ".data.old.pin == \"${old_digest}\" and .data.new.version == \"2\""
check "the old image is gone from the host, its digest kept" 5 bash -c "! docker image inspect ${old_digest} >/dev/null 2>&1"
check "updated runs" 30 is updated '.status == "running" and .condition == "ok"'
check "one tracked container for it" 5 bash -c "[ \"\$(containers | jq '[.[] | select(.key == \"compose:site/updated\")] | length')\" = 1 ]"

log "a plain container recreated under a random name"
docker run -d --name plain --restart unless-stopped alpine:3 sleep 100000 >/dev/null
check "plain is tracked by its name" 30 is plain '.key == "name:plain" and .status == "running"'
docker stop -t 1 plain >/dev/null
docker rm plain >/dev/null
docker create --name zealous_turing --restart unless-stopped e2e/app:latest sleep 100000 >/dev/null
docker rename zealous_turing plain
docker start plain >/dev/null
check "the replacement is plain's image update" 30 has_event plain imageUpdated
check "the random name left nothing behind" 5 bash -c "! containers | jq -e '.[] | select(.name == \"zealous_turing\")'"

log "an update in place"
docker update --memory 64m --memory-swap 64m web >/dev/null
check "is a configuration change" 30 has_event web configChanged '.data.changes | map(.path) | index("memory")'

log "what happens while Contmon is stopped"
"${MONITORING[@]}" stop contmon 2>/dev/null
sent_before=$(notifications | wc -l)
docker stop -t 1 flaky >/dev/null
docker run -d --name newcomer alpine:3 sleep 100000 >/dev/null
docker rm -f oomer >/dev/null
"${MONITORING[@]}" start contmon 2>/dev/null
check "Contmon is back" 60 bash -c "curl -fsS http://127.0.0.1:8080/api/health | jq -e .docker"
check "the stop it missed" 30 has_event flaky exited '.data.missed == true'
check "the container it missed the creation of" 10 has_event newcomer created '.data.missed == true'
check "the container removed meanwhile" 10 is oomer '.status == "absent"'
check "the time it didn't watch is unknown on the timeline" 10 bash -c "
  [ \"\$(sqlite3 /var/lib/docker/volumes/monitoring_contmon-data/_data/contmon.db \"SELECT count(*) FROM spans WHERE status = 'unknown'\")\" -gt 0 ]"
check "a removal is reported a minute later" 120 has_event oomer removed
check "nothing known before is notified again, nor a stop" 5 bash -c "[ \"\$(notifications | wc -l)\" = ${sent_before} ]"

log "recreated in the same run that restarts Contmon"
# Compose creates the replacement just before Contmon stops, and starts it while Contmon doesn't watch: found
# running by the first comparison after the restart, it must not stay "unknown" on the timeline. The socket proxy
# is paused meanwhile, so that Contmon surely doesn't get the event of the creation before it stops.
docker pause socket-proxy >/dev/null
"${SITE[@]}" up -d --no-start --force-recreate --no-deps web 2>/dev/null
"${MONITORING[@]}" stop contmon 2>/dev/null
docker unpause socket-proxy >/dev/null
docker start web >/dev/null
# Contmon waits for the proxy's health check, which failed while it was paused.
wait_until 90 bash -c "[ \"\$(docker inspect -f '{{.State.Health.Status}}' socket-proxy)\" = healthy ]"
"${MONITORING[@]}" start contmon
check "Contmon is back" 60 bash -c "curl -fsS http://127.0.0.1:8080/api/health | jq -e .docker"
check "the recreated container is running" 10 is web '.status == "running"'
check "and its timeline's latest row says so" 10 bash -c "
  [ \"\$(sqlite3 /var/lib/docker/volumes/monitoring_contmon-data/_data/contmon.db \"SELECT status FROM spans WHERE slot_id =
    (SELECT id FROM slots WHERE key = 'compose:site/web') ORDER BY start DESC LIMIT 1\")\" = running ]"

log "the timeline"
check "every tracked container has a row" 10 bash -c "
  [ \"\$(${RPC} timeline.get '{\"range\":\"7d\"}' | jq '.rows | length')\" -ge \"\$(containers | jq 'length')\" ]"
check "the looping crasher is red on it" 5 bash -c "
  ${RPC} timeline.get '{\"range\":\"24h\"}' | jq -e --argjson id \$(row crasher | jq .id) '.rows[] | select(.container == \$id) | .buckets | index(\"bad\")'"

log "the socket proxy refused nothing Contmon asked"
check "no blocked request in the proxy's log" 5 bash -c "! docker logs socket-proxy 2>&1 | grep -i 'blocked'"

log "memory"
mem=$(docker stats --no-stream --format '{{.MemUsage}}' contmon | cut -d/ -f1)
log "Contmon uses ${mem}"

log "all ${passed} checks passed"
