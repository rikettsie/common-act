# Development commands. Run `just` to list them.

set dotenv-load

# List available recipes.
default:
    @just --list

# Build and start the whole stack (app, db, mailpit, caddy): https://demo.localhost:8443
up:
    docker compose up -d --build --wait

# Stop the stack (data volumes are kept).
down:
    docker compose down

# Start only the database and Mailpit, to run the app on the host with `just run`.
services:
    docker compose up -d --wait db mailpit

# Run the app on the host (needs `just services`).
run:
    cargo run

# Apply pending migrations to the database in DATABASE_URL.
migrate:
    cargo run -- migrate

# Load the fictional « Résidence Démo » data (idempotent).
seed:
    docker compose exec -T db psql -U "$POSTGRES_USER" -d "$POSTGRES_DB" -v ON_ERROR_STOP=1 -q < dev/seed.sql

# Open a psql shell on the development database.
psql:
    docker compose exec db psql -U "$POSTGRES_USER" -d "$POSTGRES_DB"

# Run the test suite (starts the database if needed).
test *args: services
    cargo test {{args}}

# Everything CI checks: format, lints, tests, docs.
check: services
    cargo fmt --check
    cargo clippy --all-targets -- -D warnings
    cargo test
    cargo doc --no-deps

# Line coverage of the library by the whole test suite (needs cargo-llvm-cov).
# Lists the lines no test reaches; `cargo llvm-cov --open` for a browsable report.
coverage *args: services
    cargo llvm-cov --no-fail-fast --summary-only --show-missing-lines \
        --ignore-filename-regex '(tests/|src/main\.rs)' {{args}}

# Refresh the offline query data in .sqlx after changing a query.
prepare: services
    cargo sqlx prepare -- --all-targets

# Audit dependencies: vulnerabilities, licences, sources (needs cargo-deny).
deny:
    cargo deny check

# Build the release image common-act:vX.Y.Z from the matching git tag.
image version:
    #!/usr/bin/env bash
    set -euo pipefail
    tag="{{version}}"
    [[ "$tag" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "expected a version like v0.1.0, got $tag" >&2; exit 1; }
    git rev-parse --verify --quiet "refs/tags/$tag" >/dev/null || { echo "tag $tag does not exist" >&2; exit 1; }
    workdir="$(mktemp -d)"
    trap 'rm -rf "$workdir"' EXIT
    # Build from the tagged tree, not the working copy, so local changes never ship.
    git archive "$tag" | tar -x -C "$workdir"
    docker build --tag "common-act:$tag" "$workdir"
    echo "built common-act:$tag"

# Run a platform admin command locally, e.g. just admin grant you@example.org --first-name … --last-name …
[positional-arguments]
admin *args:
    cargo run -q -- admin "$@"

# --- Production (needs DEPLOY_HOST in .env; see ops/provisioning.md) ---

# Deploy release vX.Y.Z (build it first with `just image vX.Y.Z`).
deploy version:
    ops/deploy.sh deploy {{version}}

# Start the previous release again.
rollback:
    ops/deploy.sh rollback

# Follow the production app logs.
logs:
    ssh "$DEPLOY_HOST" /srv/common-act/ops/compose.sh logs --follow --tail 200 app

# A transaction left open locks rows the application then waits for: after
# 5 minutes without a statement, the server ends it (as a rollback).
# Open a psql shell on the production database (read carefully before typing).
psql-prod:
    ssh -t "$DEPLOY_HOST" 'cd /srv/common-act && set -a && . ./.env && set +a && ./ops/compose.sh exec -e PGOPTIONS="-c idle_in_transaction_session_timeout=5min" db psql -U "$POSTGRES_USER" -d "$POSTGRES_DB"'

# Run a production backup now.
backup-now:
    ssh "$DEPLOY_HOST" /srv/common-act/ops/backup.sh

# Restore the latest backup into a throwaway local database and check it.
restore-test:
    ops/restore-test.sh

# Lint ops scripts and validate both compose files, as CI does.
lint-ops:
    docker run --rm -v "$PWD:/repo:ro" -w /repo koalaman/shellcheck:stable ops/*.sh
    docker compose -f compose.yaml --env-file .env.example config --quiet
    APP_VERSION=v0.0.0 docker compose -f compose.prod.yaml --env-file ops/server.env.example config --quiet

# Redirect a community's own domain to its subdomain (ops/redirect.sh):
#   just redirect-prod add <subdomain> <domain> [<domain>...] | remove <domain> | list
[positional-arguments]
redirect-prod *args:
    #!/usr/bin/env bash
    set -euo pipefail
    ssh "$DEPLOY_HOST" "/srv/common-act/ops/redirect.sh $(printf '%q ' "$@")"

# Run a platform admin command on the production server (arguments are escaped for SSH).
[positional-arguments]
admin-prod *args:
    #!/usr/bin/env bash
    set -euo pipefail
    ssh "$DEPLOY_HOST" "/srv/common-act/ops/compose.sh exec -T app common-act admin $(printf '%q ' "$@")"
