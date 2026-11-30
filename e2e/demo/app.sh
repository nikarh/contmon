#!/bin/sh
# A stand-in for the demo's services: stays up and healthy, and misbehaves when asked to (a file in /tmp, an
# environment it can't work with), as real ones do.
#
#   app serve    a service: /tmp/unhealthy fails its health check, /tmp/leak makes it run out of memory
#   app job      a one-shot: done after JOB_SECONDS, fails when /state/fail exists
set -u
trap 'exit 0' TERM INT

case "${1:-serve}" in
  serve)
    case "${DATABASE_URL:-postgres://app@db/app}" in
      *@db/* | *@db:*) ;;
      *)
        sleep 1
        echo "can't connect to the database at ${DATABASE_URL#*@}" >&2
        exit 1
        ;;
    esac
    touch /tmp/healthy
    while :; do
      if [ -e /tmp/leak ]; then
        rm -f /tmp/leak
        exec tail /dev/zero
      fi
      [ -e /tmp/unhealthy ] && rm -f /tmp/healthy /tmp/unhealthy
      sleep 1
    done
    ;;
  job)
    sleep "${JOB_SECONDS:-2}"
    if [ -e /state/fail ]; then
      echo "upload failed: connection reset by peer" >&2
      exit 2
    fi
    ;;
esac
