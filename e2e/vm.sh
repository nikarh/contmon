#!/usr/bin/env bash
# A disposable Debian VM with Docker, for the end-to-end tests: containers are started, crashed, recreated and
# updated there, never on this machine.
#
# QEMU/KVM runs as the current user; the VM reaches the host only through user-mode networking (SSH, and the UI's
# port forwarded on request).
#
#   e2e/vm.sh up                    boot the VM on a fresh disk, wait until it is ready
#   e2e/vm.sh ssh ...               run a command in the VM, or open a shell
#   e2e/vm.sh put <local> <remote>  copy a file into the VM
#   e2e/vm.sh forward <port> <vm port>   forward 127.0.0.1:<port> here to 127.0.0.1:<vm port> in the VM, until
#                                   stopped
#   e2e/vm.sh down                  stop the VM (its disk is thrown away)
#   e2e/vm.sh destroy               stop the VM and delete its image
#
# Each boot starts from an image, on a throwaway disk. The image is provisioned once (cloud-init installs Docker
# and pulls the images the scenarios use, a few minutes) and kept as vm-<hash of the provisioning>.qcow2; a change
# to the provisioning makes a new one.
#
# Memory is kept small (CONTMON_VM_MEMORY, 1536M): Docker and a dozen small containers fit.
#
# Needs qemu-system-x86_64, qemu-img, genisoimage (or mkisofs), ssh, curl, and read/write access to /dev/kvm.
set -euo pipefail

STATE_DIR="${CONTMON_VM_DIR:-${XDG_CACHE_HOME:-${HOME}/.cache}/contmon-e2e}"
DEBIAN_URL="https://cloud.debian.org/images/cloud/trixie/latest/debian-13-genericcloud-amd64.qcow2"
KEY="${STATE_DIR}/id_ed25519"
SSH_PORT="${CONTMON_VM_SSH_PORT:-2241}"
SSH_USER=debian
MEMORY="${CONTMON_VM_MEMORY:-1536M}"
CPUS="${CONTMON_VM_CPUS:-2}"
DIR="${STATE_DIR}/vm"
DISK="${DIR}/disk.qcow2"
PIDFILE="${DIR}/qemu.pid"
CONSOLE_LOG="${DIR}/console.log"

# The images the scenarios and the demo run, pulled while provisioning.
IMAGES=(
  alpine:3
  registry:3
  ghcr.io/nicholas-fedor/watchtower:1.17.1
  ghcr.io/wollomatic/socket-proxy:1.13.2
  caddy:2-alpine
  postgres:17-alpine
  redis:7-alpine
)

ssh_opts=(
  -i "${KEY}"
  -p "${SSH_PORT}"
  -o StrictHostKeyChecking=no
  -o UserKnownHostsFile=/dev/null
  -o LogLevel=ERROR
  -o IdentitiesOnly=yes
  -o ConnectTimeout=5
  -o ControlMaster=auto
  -o "ControlPath=${XDG_RUNTIME_DIR:-/tmp}/contmon-e2e-%C"
  -o ControlPersist=60
  -o ServerAliveInterval=2
  -o ServerAliveCountMax=3
)

log() { printf '[vm] %s\n' "$*" >&2; }
trap 'status=$?; ((status == 0)) || log "exited with status ${status} after: ${BASH_COMMAND}"' EXIT

is_running() {
  [[ -f "${PIDFILE}" ]] && kill -0 "$(cat "${PIDFILE}")" 2>/dev/null
}

vm_ssh() {
  ssh "${ssh_opts[@]}" "${SSH_USER}@127.0.0.1" "$@"
}

download() { # url file
  [[ -f "$2" ]] && return
  log "downloading $1"
  curl -fL --progress-bar -o "$2.part" "$1"
  mv "$2.part" "$2"
}

user_data() {
  cat <<EOF
#cloud-config
users:
  - name: debian
    sudo: ALL=(ALL) NOPASSWD:ALL
    shell: /bin/bash
    ssh_authorized_keys:
      - $(cat "${KEY}.pub")
package_update: true
packages:
  - curl
  - jq
  - python3
  - sqlite3
runcmd:
  - curl -fsSL https://get.docker.com | sh
  - usermod -aG docker debian
$(printf '  - docker pull %s\n' "${IMAGES[@]}")
  - apt-get clean
  - touch /var/lib/contmon-e2e-ready
EOF
}

# The provisioned image, named by what provisioning does (and the key it lets in).
image() {
  local hash
  hash=$(user_data | sha256sum | cut -c1-16)
  echo "${STATE_DIR}/vm-${hash}.qcow2"
}

seed() {
  local seed_dir="${DIR}/seed"
  mkdir -p "${seed_dir}"
  printf 'instance-id: contmon-e2e\nlocal-hostname: contmon-e2e\n' >"${seed_dir}/meta-data"
  user_data >"${seed_dir}/user-data"
  local mkiso
  mkiso="$(command -v genisoimage || command -v mkisofs)"
  "${mkiso}" -quiet -output "${DIR}/seed.iso" -volid cidata -joliet -rock \
    "${seed_dir}/user-data" "${seed_dir}/meta-data"
}

provision() {
  local target base="${STATE_DIR}/debian-13-genericcloud-amd64.qcow2"
  target=$(image)
  download "${DEBIAN_URL}" "${base}"
  log "provisioning ${target##*/} (a few minutes, once)"
  qemu-img create -q -f qcow2 -F qcow2 -b "${base}" "${DISK}" 20G
  boot
  wait_ready 1200
  vm_ssh 'sudo fstrim -a && sudo poweroff' 2>/dev/null || true
  wait_exit 120 || { log "didn't power off; see ${CONSOLE_LOG}"; exit 1; }
  rm -f "${STATE_DIR}"/vm-*.qcow2
  qemu-img convert -q -f qcow2 -O qcow2 "${DISK}" "${target}.part"
  mv "${target}.part" "${target}"
  rm -f "${DISK}"
  log "provisioned"
}

create() {
  local target
  target=$(image)
  [[ -f "${target}" ]] || provision
  qemu-img create -q -f qcow2 -F qcow2 -b "${target}" "${DISK}" 20G
}

boot() {
  seed
  log "booting (console log: ${CONSOLE_LOG})"
  qemu-system-x86_64 \
    -name contmon-e2e \
    -machine q35,accel=kvm \
    -cpu host \
    -smp "${CPUS}" \
    -m "${MEMORY}" \
    -drive "file=${DISK},if=virtio,discard=unmap" \
    -drive "file=${DIR}/seed.iso,if=virtio,media=cdrom" \
    -netdev "user,id=net,hostfwd=tcp:127.0.0.1:${SSH_PORT}-:22" \
    -device virtio-net-pci,netdev=net \
    -display none \
    -serial "file:${CONSOLE_LOG}" \
    -daemonize \
    -pidfile "${PIDFILE}" 8>&-
}

ready() {
  vm_ssh test -f /var/lib/contmon-e2e-ready 2>/dev/null
}

wait_ready() { # <seconds>
  local deadline=$((SECONDS + $1))
  until ready; do
    if ((SECONDS > deadline)); then
      log "timed out; see ${CONSOLE_LOG}"
      exit 1
    fi
    if ! is_running; then
      log "VM exited; see ${CONSOLE_LOG}"
      exit 1
    fi
    sleep 0.5
  done
}

wait_exit() { # <seconds>
  local pid deadline=$((SECONDS + $1))
  pid="$(cat "${PIDFILE}" 2>/dev/null)" || return 0
  while kill -0 "${pid}" 2>/dev/null; do
    ((SECONDS < deadline)) || return 1
    sleep 0.2
  done
  rm -f "${PIDFILE}"
}

up() {
  mkdir -p "${DIR}"
  [[ -f "${KEY}" ]] || ssh-keygen -q -t ed25519 -N '' -f "${KEY}"
  (
    flock 8
    if is_running; then
      log "already running"
    else
      rm -f "${DISK}"
      create
      boot
    fi
  ) 8>"${DIR}/.boot.lock"
  log "waiting until it is ready"
  wait_ready 300
  log "ready"
}

forward() { # <port> <vm port>
  exec ssh -o ControlMaster=no -o ControlPath=none -o ExitOnForwardFailure=yes "${ssh_opts[@]}" \
    -N -L "127.0.0.1:$1:127.0.0.1:$2" "${SSH_USER}@127.0.0.1"
}

down() {
  if is_running; then
    ssh "${ssh_opts[@]}" -O exit "${SSH_USER}@127.0.0.1" 2>/dev/null || true
    local pid
    pid="$(cat "${PIDFILE}")"
    kill "${pid}" 2>/dev/null || true
    wait_exit 10 || kill -9 "${pid}" 2>/dev/null || true
    log "stopped"
  fi
  rm -f "${PIDFILE}" "${DISK}"
}

destroy() {
  down
  rm -rf "${DIR}"
  rm -f "${STATE_DIR}"/vm-*.qcow2
  log "image deleted (the download is kept in ${STATE_DIR})"
}

case "${1:-}" in
  up) up ;;
  ssh) shift; trap - EXIT; vm_ssh "$@" ;;
  put) vm_ssh "cat > '$3'" <"$2" ;;
  forward) trap - EXIT; forward "$2" "$3" ;;
  down) down ;;
  destroy) destroy ;;
  *)
    sed -n '2,22p' "$0" | sed 's/^# \{0,1\}//'
    exit 1
    ;;
esac
