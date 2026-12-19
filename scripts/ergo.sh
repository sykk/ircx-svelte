#!/usr/bin/env bash
# Runs a local Ergo IRC server for development and tests.
#   scripts/ergo.sh        start (or restart) it
#   scripts/ergo.sh stop   remove it
# Plaintext on 127.0.0.1:6667, TLS (self-signed) on 127.0.0.1:6697.
# Its data (accounts, history) lives in the ircx-ergo-data volume.
set -euo pipefail
NAME=ircx-ergo
IMAGE=ghcr.io/ergochat/ergo:stable
# Settings beyond Ergo's defaults, as environment overrides:
#   message deletion (draft/message-redaction) for your own messages;
#   no per-IP connection limits: every test connection (and soju's, from
#   scripts/soju.sh) comes from the same Docker address;
#   no fakelag, so tests can send many messages quickly.
SETTINGS=(
  -e ERGO__HISTORY__RETENTION__ALLOW_INDIVIDUAL_DELETE=true
  -e 'ERGO__SERVER__IP_LIMITS={count: false, throttle: false}'
  -e ERGO__FAKELAG__ENABLED=false
)

if [[ "${1:-}" == "stop" ]]; then
  docker rm -f "$NAME" >/dev/null && echo "stopped $NAME"
  exit 0
fi

docker rm -f "$NAME" ircclient-ergo >/dev/null 2>&1 || true
docker run -d --name "$NAME" -p 127.0.0.1:6667:6667 -p 127.0.0.1:6697:6697 \
  -v "${ERGO_VOLUME:-ircx-ergo-data}:/ircd" "${SETTINGS[@]}" "$IMAGE" >/dev/null
echo "Ergo running on 127.0.0.1:6667 (container: $NAME)"
