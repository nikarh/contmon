#!/usr/bin/env bash
# The Vite dev server on http://localhost:5173 alone, its API from a Contmon running elsewhere: the UI as it is here,
# on that Contmon's containers. Usage: scripts/dev-remote.sh <url>, for example https://contmon.example.org.
#
# Behind a proxy that signs people in, the proxy has to see a signed-in browser's session cookie: `name=value` in
# CONTMON_UI_COOKIE, or in dev/remote-cookie. Contmon only reads, so nothing the UI does changes the containers there.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
if [[ $# -ne 1 ]]; then
  echo "usage: $0 <url of a running Contmon>" >&2
  exit 2
fi
if [[ -z "${CONTMON_UI_COOKIE:-}" && -f "$root/dev/remote-cookie" ]]; then
  CONTMON_UI_COOKIE="$(tr -d '\n' < "$root/dev/remote-cookie")"
fi
export CONTMON_UI="$1" CONTMON_UI_COOKIE="${CONTMON_UI_COOKIE:-}"
exec npm --prefix "$root/web" run dev
