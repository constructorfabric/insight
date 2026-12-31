#!/bin/bash
set -euo pipefail

if [ "$#" -ne 2 ]; then
  exit 2
fi

port="$1"
path="$2"

case "$port" in
  ''|*[!0-9]*) exit 2 ;;
esac

case "$path" in
  /*) ;;
  *) exit 2 ;;
esac

exec 3<>"/dev/tcp/127.0.0.1/${port}"
printf 'GET %s HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n' "$path" >&3
IFS= read -r -t 4 status_line <&3 || exit 1

case "$status_line" in
  HTTP/1.0\ 200*|HTTP/1.1\ 200*) exit 0 ;;
  *) exit 1 ;;
esac
