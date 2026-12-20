#!/usr/bin/env bash
# Restores the latest backup into a throwaway local PostgreSQL and checks it.
# Runs on the maintainer's machine, where the age private key lives.
#
# Needs: rclone with a remote named `common-act-backups` pointing at the
# bucket, BACKUP_AGE_KEY (path to the private key), age and docker.
set -euo pipefail

: "${BACKUP_AGE_KEY:?set BACKUP_AGE_KEY to the path of the age private key}"
readonly REMOTE=common-act-backups:
readonly CONTAINER=common-act-restore-test

work="$(mktemp -d)"
cleanup() {
    docker rm -f "$CONTAINER" >/dev/null 2>&1 || true
    rm -rf "$work"
}
trap cleanup EXIT

latest="$(rclone lsf "${REMOTE}daily" | sort | tail -n 1)"
[[ -n "$latest" ]] || { echo "no backup found in ${REMOTE}daily" >&2; exit 1; }
echo "==> latest backup: $latest"

rclone copyto "${REMOTE}daily/$latest" "$work/$latest"
age --decrypt --identity "$BACKUP_AGE_KEY" "$work/$latest" | tar -x -C "$work"

docker run -d --name "$CONTAINER" -e POSTGRES_PASSWORD=restore postgres:18 >/dev/null
until docker exec "$CONTAINER" pg_isready -U postgres >/dev/null 2>&1; do sleep 1; done

echo "==> restoring the database"
docker exec "$CONTAINER" createdb -U postgres restored
# Roles are cluster-wide and not part of the dump: restore without owners or grants.
docker exec -i "$CONTAINER" pg_restore --no-owner --no-privileges -U postgres -d restored \
    < "$work/database.dump"

echo "==> row counts"
docker exec "$CONTAINER" psql -U postgres -d restored -Atc "
    select 'communities', count(*) from communities
    union all select 'memberships', count(*) from memberships
    union all select 'subjects', count(*) from subjects
    union all select 'polls', count(*) from polls
    union all select 'migrations', count(*) from _sqlx_migrations"

communities="$(docker exec "$CONTAINER" psql -U postgres -d restored -Atc 'select count(*) from communities')"
[[ "$communities" -ge 1 ]] || { echo "!! restored database has no community" >&2; exit 1; }

attachments="$(tar -tf "$work/attachments.tar" | wc -l)"
echo "==> attachments archive: $attachments entries"
echo "==> restore test passed"
