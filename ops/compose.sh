#!/usr/bin/env bash
# Runs docker compose on the server with the production files.
# Usage (on the server, from anywhere): /srv/common-act/ops/compose.sh <args>
set -euo pipefail
cd /srv/common-act
exec docker compose -f compose.prod.yaml --env-file .env --env-file release.env "$@"
