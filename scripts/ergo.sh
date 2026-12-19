#!/usr/bin/env bash
# Runs a local Ergo IRC server for development and tests.
#   scripts/ergo.sh        start (or restart) it
#   scripts/ergo.sh stop   remove it
# Plaintext on 127.0.0.1:6667, TLS (self-signed) on 127.0.0.1:6697.
set -euo pipefail
NAME=ircx-ergo
IMAGE=ghcr.io/ergochat/ergo:stable

if [[ "${1:-}" == "stop" ]]; then
  docker rm -f "$NAME" >/dev/null && echo "stopped $NAME"
  exit 0
fi

docker rm -f "$NAME" ircclient-ergo >/dev/null 2>&1 || true
docker run -d --name "$NAME" -p 127.0.0.1:6667:6667 -p 127.0.0.1:6697:6697 "$IMAGE" >/dev/null
echo "Ergo running on 127.0.0.1:6667 (container: $NAME)"
