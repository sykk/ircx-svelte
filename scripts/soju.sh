#!/usr/bin/env bash
# Runs a local soju bouncer in front of the local Ergo (scripts/ergo.sh), for
# development and tests.
#   scripts/soju.sh        build the image and start (or restart) it
#   scripts/soju.sh stop   remove it
# Plaintext on 127.0.0.1:6668. It keeps no data between restarts: each start
# creates a fresh test user (SOJU_USER / SOJU_PASSWORD below), test-only
# credentials for this throwaway bouncer.
set -euo pipefail
NAME=ircx-soju
IMAGE=ircx-soju
SOJU_USER=${SOJU_USER:-ircx-test}
SOJU_PASSWORD=${SOJU_PASSWORD:-ircx-test-password}

if [[ "${1:-}" == "stop" ]]; then
  docker rm -f "$NAME" >/dev/null && echo "stopped $NAME"
  exit 0
fi

docker build -q -t "$IMAGE" "$(dirname "$0")/soju" >/dev/null
docker rm -f "$NAME" >/dev/null 2>&1 || true
# Host networking, so the bouncer reaches Ergo on 127.0.0.1:6667.
docker run -d --name "$NAME" --network host "$IMAGE" >/dev/null
for _ in $(seq 50); do
  docker exec "$NAME" test -S /var/lib/soju/admin.sock 2>/dev/null && break
  sleep 0.2
done
docker exec "$NAME" sojuctl -config /etc/soju/config user create \
  -username "$SOJU_USER" -password "$SOJU_PASSWORD" >/dev/null
echo "soju running on 127.0.0.1:6668 (container: $NAME, user: $SOJU_USER)"
