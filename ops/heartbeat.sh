#!/usr/bin/env bash
# Pings the external heartbeat service while all is well (0039). Runs on the
# server every 5 minutes from the systemd timer.
#
# `admin check` fails when the sweeper is late or jobs die, keep failing or
# wait untaken (failing emails, mostly). The service then tells the
# operator by its own email: at once when this script reports a failure,
# and when pings stop coming because the server, Docker or the app is down.
set -euo pipefail

readonly APP_DIR=/srv/common-act
cd "$APP_DIR"

set -a
# shellcheck source=/dev/null
. ./.env
set +a

if [[ -z "${HEARTBEAT_URL:-}" ]]; then
    exit 0
fi

# --fail: an error answer (a 404 for a mistyped or deleted check) is a
# failure, not a silent success; curl's message gives the status, never the
# URL, which is a secret. The unit then fails too (`systemctl --failed`).
ping() {
    curl --silent --show-error --fail --max-time 10 --retry 3 --output /dev/null \
        --data-raw "$2" "$1" && return
    echo "cannot ping the heartbeat service: check HEARTBEAT_URL in .env" >&2
    return 1
}

if report="$(./ops/compose.sh exec -T app common-act admin check 2>&1)"; then
    ping "$HEARTBEAT_URL" "$report"
else
    echo "check failed: $report" >&2
    # Healthchecks.io convention: /fail reports a failure at once.
    ping "$HEARTBEAT_URL/fail" "$report"
fi
