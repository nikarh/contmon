#!/usr/bin/env bash
# Contmon against this machine's Docker (it only reads), with its database in dev/, and the Vite dev server (with
# hot reload) at http://localhost:5173, which passes /api to it. Stop both with Ctrl-C.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
mkdir -p dev

export CONTMON_DATABASE="${CONTMON_DATABASE:-dev/contmon.db}"
export CONTMON_LISTEN="${CONTMON_LISTEN:-127.0.0.1:8080}"
export RUST_LOG="${RUST_LOG:-contmon=debug,info}"

trap 'kill 0' EXIT
cargo run &
npm --prefix web run dev
