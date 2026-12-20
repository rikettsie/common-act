#!/usr/bin/env bash
# Deploys release vX.Y.Z to the server, from the maintainer's machine.
#
#   ops/deploy.sh deploy vX.Y.Z   copy the image and config, back up, migrate,
#                                 start, check health; roll back on failure
#   ops/deploy.sh rollback        start the previous release again
#
# Needs DEPLOY_HOST (e.g. deploy@vps) and the image common-act:vX.Y.Z built
# by `just image vX.Y.Z`. Migrations are never reverted: they are written to
# stay compatible with the previous release (expand, then contract).
set -euo pipefail

readonly APP_DIR=/srv/common-act
readonly HEALTH_TIMEOUT_SECONDS=60

: "${DEPLOY_HOST:?set DEPLOY_HOST, e.g. deploy@vps, in your local .env}"

# Commands are built locally from values this script controls (versions are
# validated, paths are constants), so client-side expansion is intended.
# shellcheck disable=SC2029
remote() { ssh "$DEPLOY_HOST" "$@"; }

require_version() {
    [[ "${1:-}" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || {
        echo "expected a version like v0.1.0, got '${1:-}'" >&2
        exit 1
    }
}

wait_until_healthy() {
    local deadline=$((SECONDS + HEALTH_TIMEOUT_SECONDS))
    until remote "$APP_DIR/ops/compose.sh exec -T app common-act healthcheck" >/dev/null 2>&1; do
        if ((SECONDS >= deadline)); then
            return 1
        fi
        sleep 3
    done
}

start_release() {
    local version="$1"
    remote "printf 'APP_VERSION=%s\n' '$version' > $APP_DIR/release.env"
    remote "$APP_DIR/ops/compose.sh up -d --build --remove-orphans db app caddy"
}

deploy() {
    local version="$1"
    require_version "$version"
    docker image inspect "common-act:$version" >/dev/null 2>&1 || {
        echo "image common-act:$version not found: run 'just image $version' first" >&2
        exit 1
    }

    echo "==> copying configuration from tag $version"
    tree="$(mktemp -d)"
    trap 'rm -rf "$tree"' EXIT
    git archive "$version" compose.prod.yaml ops | tar -x -C "$tree"
    rsync -a --delete "$tree/ops/" "$DEPLOY_HOST:$APP_DIR/ops/"
    rsync -a "$tree/compose.prod.yaml" "$DEPLOY_HOST:$APP_DIR/compose.prod.yaml"

    echo "==> copying image common-act:$version"
    docker save "common-act:$version" | gzip | remote "gunzip | docker load"

    local previous
    previous="$(remote "sed -n 's/^APP_VERSION=//p' $APP_DIR/release.env 2>/dev/null || true")"
    if [[ -n "$previous" ]]; then
        remote "printf 'APP_VERSION=%s\n' '$previous' > $APP_DIR/previous-release.env"
        echo "==> backing up before deployment (current release: $previous)"
        remote "$APP_DIR/ops/backup.sh"
    fi

    echo "==> migrating"
    remote "printf 'APP_VERSION=%s\n' '$version' > $APP_DIR/release.env"
    remote "$APP_DIR/ops/compose.sh up -d --wait db"
    remote "$APP_DIR/ops/compose.sh --profile migrate run --rm migrate"
    # The app role's password comes from the server's .env; psql reads it as a
    # variable so it is never interpolated into the SQL text.
    remote "cd $APP_DIR && set -a && . ./.env && set +a && \
        echo \"alter role common_act_app password :'pw';\" | \
        ./ops/compose.sh exec -T db psql -v ON_ERROR_STOP=1 -q \
            -U \"\$POSTGRES_USER\" -d \"\$POSTGRES_DB\" -v pw=\"\$APP_DB_PASSWORD\""

    echo "==> starting $version"
    start_release "$version"
    if wait_until_healthy; then
        echo "==> $version is live"
        return
    fi

    echo "!! $version is not healthy after ${HEALTH_TIMEOUT_SECONDS}s" >&2
    if [[ -n "$previous" ]]; then
        echo "!! rolling back to $previous" >&2
        start_release "$previous"
        wait_until_healthy || echo "!! $previous is not healthy either: check 'just logs'" >&2
    fi
    exit 1
}

rollback() {
    local previous
    previous="$(remote "sed -n 's/^APP_VERSION=//p' $APP_DIR/previous-release.env 2>/dev/null || true")"
    [[ -n "$previous" ]] || { echo "no previous release recorded on the server" >&2; exit 1; }
    echo "==> rolling back to $previous"
    start_release "$previous"
    wait_until_healthy || { echo "!! $previous is not healthy: check 'just logs'" >&2; exit 1; }
    echo "==> $previous is live"
}

case "${1:-}" in
    deploy) deploy "${2:-}" ;;
    rollback) rollback ;;
    *) echo "usage: $0 deploy vX.Y.Z | rollback" >&2; exit 1 ;;
esac
