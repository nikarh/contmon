#!/usr/bin/env bash
# The demo the README's screenshots are taken of: runs in the VM as root (`e2e/run.sh demo` copies everything to
# /opt/contmon). An online shop and a few tools (demo/*.yaml, made-up images built here and a few real ones) live
# through ten days in a few minutes: the VM's clock is set ten days back, then moved forward from one thing that
# happens to the next (an update, a bad deploy that loops until it's fixed, OOM kills, a failed backup, ...), and
# ends at the real time again, with one service failing its health check right now.
set -euo pipefail
cd /opt/contmon

SHOP=(docker compose -f demo/shop.yaml)
TOOLS=(docker compose -f demo/tools.yaml)
MONITORING=(docker compose -f compose/monitoring.yaml)
export DOCKER_GID CONTMON_IMAGE=ghcr.io/nikarh/contmon:0.1 CONTMON_TOML=../demo/contmon.toml
DOCKER_GID=$(getent group docker | cut -d: -f3)

log() { LC_ALL=C printf '[demo %s] %s\n' "$(date -u '+%a %d %H:%M')" "$*" >&2; }

wait_until() { # <seconds> <command...>
  local deadline=$((SECONDS + $1))
  shift
  until "$@" >/dev/null 2>&1; do
    if ((SECONDS >= deadline)); then
      log "timed out waiting for: $*"
      exit 1
    fi
    sleep 0.5
  done
}
healthy() { [[ $(docker inspect -f '{{.State.Health.Status}}' "$1") == healthy ]]; }

# The real time, whatever the clock says: where it was when the demo started, plus the time since.
real_start=$(date +%s)
uptime_start=$(cut -d' ' -f1 /proc/uptime)
real_now() { awk -v s="${real_start}" -v u="${uptime_start}" '{ printf "%d\n", s + $1 - u }' /proc/uptime; }

# Day 0 is ten days before today (UTC).
day0=$(($(date -u -d "$(date -u +%F)" +%s) - 10 * 86400))
# Before the clock moves: what was just done has settled (health checks passed, as they do a second after a start),
# and Contmon has taken its events in, so that none of it is dated after the move.
settle() {
  # shellcheck disable=SC2016 # expanded by that bash
  wait_until 120 bash -c '[[ -z $(docker ps -q --filter health=starting) ]]'
  sleep 2
}
# Moves the clock forward to a time of a day, or to a number of seconds before the real time.
at() { # <day> <HH:MM> | now-<seconds>   (LOOPING=1: a container is meant not to settle)
  [[ -n ${LOOPING:-} ]] || settle
  local target
  if [[ $1 == now-* ]]; then
    target=$(($(real_now) - ${1#now-}))
  else
    target=$((day0 + $1 * 86400 + $(date -u -d "1970-01-01 $2" +%s)))
  fi
  if ((target <= $(date +%s))); then
    log "can't go back to $(date -u -d "@${target}" '+%a %d %H:%M')"
    exit 1
  fi
  date -s "@${target}" >/dev/null
}

app_image() { # <name:tag> <title> <version>
  docker build -q -t "$1" --build-arg "TITLE=$2" --build-arg "VERSION=$3" -f demo/app.Dockerfile demo >/dev/null
}
backup() { docker start -a shop-backup-1 >/dev/null 2>&1 || true; }
oom() { # <container>
  docker exec "$1" touch /tmp/leak
  wait_until 30 bash -c "[[ \$(docker inspect -f '{{.RestartCount}}' $1) -gt $(docker inspect -f '{{.RestartCount}}' "$1") ]]"
  wait_until 60 healthy "$1"
}

log "cleaning up"
"${SHOP[@]}" down -v --remove-orphans -t 1 >/dev/null 2>&1 || true
"${TOOLS[@]}" down -v --remove-orphans -t 1 >/dev/null 2>&1 || true
"${MONITORING[@]}" down -v --remove-orphans -t 1 >/dev/null 2>&1 || true
docker rm -f ci-runner legacy-importer >/dev/null 2>&1 || true
mkdir -p demo/state
rm -f demo/state/fail

# Nothing sets the clock behind the demo's back. Not NTP, and not the daily upgrade either: the clock moving through
# the days sets off its timer, and an upgrade that re-executes systemd has systemd move the clock to the real time
# (the time last saved for the clock), ending the demo.
timedatectl set-ntp false 2>/dev/null || true
systemctl stop apt-daily.timer apt-daily-upgrade.timer apt-daily.service apt-daily-upgrade.service 2>/dev/null || true
# The name the UI shows for the Docker host.
grep -q app-server /etc/hosts || echo "127.0.1.1 app-server" >>/etc/hosts
hostname app-server
systemctl restart docker
# The one move back; every later one is forward.
date -s "@$((day0 + 8 * 3600))" >/dev/null
log "ten days ago"

log "building images"
docker build -q -t "${CONTMON_IMAGE}" -f compose/contmon.Dockerfile . >/dev/null
app_image ghcr.io/example/storefront:2.3.0 storefront 2.3.0
app_image ghcr.io/example/shop-api:1.8 shop-api 1.8.2
app_image ghcr.io/example/shop-worker:1.8 shop-worker 1.8.2
app_image ghcr.io/example/pg-backup:2.1 pg-backup 2.1.4
app_image ghcr.io/example/notifier:1 notifier 1.4.1
app_image ghcr.io/example/search:0.9 search 0.9.7
app_image ghcr.io/example/ci-runner:3.4 ci-runner 3.4.0
app_image ghcr.io/example/importer:0.4 importer 0.4.2

log "Contmon"
"${MONITORING[@]}" up -d --quiet-pull 2>/dev/null
wait_until 60 bash -c "curl -fsS http://127.0.0.1:8080/api/health | jq -e .docker"

at 0 08:05
log "the shop, the tools and two plain containers"
"${SHOP[@]}" up -d --quiet-pull 2>/dev/null
"${TOOLS[@]}" up -d --quiet-pull 2>/dev/null
for c in shop-proxy-1 shop-storefront-1 shop-api-1 shop-worker-1 shop-db-1 shop-cache-1 tools-notifier-1 tools-search-1; do
  wait_until 120 healthy "${c}"
done
# A CI runner that drives Docker, as root, and an importer of an older system.
docker run -d --name ci-runner --restart always -v /var/run/docker.sock:/var/run/docker.sock \
  -e RUNNER_NAME=build-1 ghcr.io/example/ci-runner:3.4 >/dev/null
docker run -d --name legacy-importer --restart unless-stopped -e SOURCE=sftp://files.example.com/export \
  ghcr.io/example/importer:0.4 >/dev/null
sleep 5

for day in 1 2 3 4 5 6 7 8 9; do
  at "${day}" 03:00
  [[ ${day} == 6 ]] && touch demo/state/fail
  log "the nightly backup"
  backup
  rm -f demo/state/fail

  case ${day} in
    1)
      at 1 10:30
      log "storefront 2.4.0"
      app_image ghcr.io/example/storefront:2.4.0 storefront 2.4.0
      STOREFRONT_TAG=2.4.0 "${SHOP[@]}" up -d --no-deps --wait storefront 2>/dev/null
      ;;
    2)
      at 2 14:10
      log "a deploy with the wrong database: the API loops"
      DB_HOST=db-primary "${SHOP[@]}" up -d --no-deps api 2>/dev/null
      sleep 20
      LOOPING=1 at 2 14:42
      log "fixed"
      "${SHOP[@]}" up -d --no-deps --wait api 2>/dev/null
      at 2 15:00
      # The loop ends on the next tick.
      sleep 20
      ;;
    3)
      at 3 19:20
      log "the worker runs out of memory"
      oom shop-worker-1
      ;;
    4)
      at 4 11:00
      log "the importer is done with"
      docker rm -f legacy-importer >/dev/null
      ;;
    5)
      at 5 09:30
      log "shop 1.8.3: the migration, then the API and the worker"
      app_image ghcr.io/example/shop-api:1.8 shop-api 1.8.3
      app_image ghcr.io/example/shop-worker:1.8 shop-worker 1.8.3
      "${SHOP[@]}" up -d --no-deps migrate 2>/dev/null
      wait_until 60 bash -c "[[ \$(docker inspect -f '{{.State.Status}}' shop-migrate-1) == exited ]]"
      "${SHOP[@]}" up -d --no-deps --wait api worker 2>/dev/null
      ;;
    6)
      at 6 08:40
      log "search restarted by hand"
      "${TOOLS[@]}" restart search 2>/dev/null
      ;;
    7)
      at 7 16:00
      log "more memory for the cache"
      CACHE_LIMIT=256m CACHE_MAX=192mb "${SHOP[@]}" up -d --no-deps --wait cache 2>/dev/null
      ;;
    8)
      at 8 21:05
      log "the worker runs out of memory again"
      oom shop-worker-1
      ;;
    9)
      at 9 13:00
      log "Contmon is updated: twenty minutes it doesn't see"
      "${MONITORING[@]}" stop contmon 2>/dev/null
      at 9 13:20
      "${MONITORING[@]}" start contmon 2>/dev/null
      wait_until 60 bash -c "curl -fsS http://127.0.0.1:8080/api/health | jq -e .docker"
      at 9 18:00
      log "notifier 1.5.0 is pulled, not deployed yet"
      app_image ghcr.io/example/notifier:1 notifier 1.5.0
      ;;
  esac
done

at now-3000
log "the worker runs out of memory once more"
oom shop-worker-1

at now-1500
log "search starts failing its health check"
docker exec tools-search-1 touch /tmp/unhealthy
wait_until 60 bash -c "[[ \$(docker inspect -f '{{.State.Health.Status}}' tools-search-1) == unhealthy ]]"

at now-30
log "now"
# A tick at the real time, and the check for newer images.
sleep 20
curl -fsS http://127.0.0.1:8080/api/health | jq -e .docker >/dev/null
log "done: $(docker ps -q | wc -l) containers running"
