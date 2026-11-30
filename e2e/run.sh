#!/usr/bin/env bash
# Runs the end-to-end scenarios in a throwaway VM (see e2e/README.md): builds a static binary, boots the VM, copies
# everything in and runs e2e/scenarios.sh there. No container runs on this machine.
#
#   e2e/run.sh              the scenarios
#   KEEP_VM=1 e2e/run.sh    leave the VM running afterwards (for screenshots, or a look around)
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

TARGET=x86_64-unknown-linux-musl
vm=e2e/vm.sh
started=$(date +%s%3N)
log() { LC_ALL=C printf '[e2e %6.1fs] %s\n' "$(($(date +%s%3N) - started))e-3" "$*" >&2; }
cleanup() {
  local status=$1
  ((status == 0)) || log "exited with status ${status} after: $2"
  jobs -p | xargs -r kill 2>/dev/null || true
  [[ -n "${KEEP_VM:-}" ]] || "${vm}" down || true
}
trap 'cleanup "$?" "${BASH_COMMAND}"' EXIT

# The VM boots while the binary builds.
"${vm}" up &
vm_up=$!

log "building the frontend and a static binary"
mise run web:build >/dev/null
mise x -- cargo zigbuild --locked --profile e2e --target "${TARGET}"
wait "${vm_up}"

log "copying into the VM"
"${vm}" ssh 'sudo rm -rf /opt/contmon && sudo mkdir -p /opt/contmon/compose && sudo chown -R debian /opt/contmon'
tar -C . -cf - e2e/scenarios.sh e2e/rpc.py e2e/compose |
  "${vm}" ssh 'tar -C /opt/contmon --strip-components=1 -xf -'
"${vm}" put "target/${TARGET}/e2e/contmon" /opt/contmon/contmon
"${vm}" ssh 'chmod +x /opt/contmon/contmon /opt/contmon/scenarios.sh'

log "running the scenarios"
"${vm}" ssh 'sudo /opt/contmon/scenarios.sh'
log "done"
