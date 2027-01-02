#!/usr/bin/env bash
# Backs up the database and attachments, encrypted with age, to Object Storage.
# Runs on the server: nightly from the systemd timer, and before each deployment.
#
# Retention: 30 daily backups, plus the first backup of each month kept for
# 12 months. The age private key is never on the server.
#
# Backups are optional: with RCLONE_CONFIG_BACKUPS_ENDPOINT empty or unset in
# .env, this script does nothing, so deployments go on without a backup.
set -euo pipefail

readonly APP_DIR=/srv/common-act
cd "$APP_DIR"

set -a
# shellcheck source=/dev/null
. ./.env
set +a

if [[ -z "${RCLONE_CONFIG_BACKUPS_ENDPOINT:-}" ]]; then
    echo "backups disabled (RCLONE_CONFIG_BACKUPS_ENDPOINT is empty): skipping"
    exit 0
fi

STAMP="$(date -u +%Y-%m-%dT%H%M%SZ)"
WORK="$(mktemp -d "$APP_DIR/backups/tmp.XXXXXX")"
ARCHIVE="common-act-$STAMP.tar.age"
readonly STAMP WORK ARCHIVE
trap 'rm -rf "$WORK"' EXIT

# Alerts go through the application's SMTP server unless ALERT_SMTP_URL is
# set, from ALERT_FROM or the application's sender (0039).
SMTP_FOR_ALERTS="${ALERT_SMTP_URL:-${SMTP_URL:-}}"
ALERT_FROM="${ALERT_FROM:-${MAIL_FROM_ADDRESS:-}}"

alert() {
    if [[ -z "$SMTP_FOR_ALERTS" || -z "${ALERT_TO:-}" || -z "$ALERT_FROM" ]]; then
        echo "alert settings missing in .env: cannot send the failure alert" >&2
        return
    fi
    local subject
    subject="common act: backup failed on $(hostname)"
    printf 'From: %s\r\nTo: %s\r\nSubject: %s\r\n\r\n%s\r\n' \
        "$ALERT_FROM" "$ALERT_TO" "$subject" "$1" \
        | curl --silent --show-error --ssl-reqd --url "$SMTP_FOR_ALERTS" \
            --mail-from "$ALERT_FROM" --mail-rcpt "$ALERT_TO" --upload-file - \
        || echo "cannot send the failure alert" >&2
}
trap 'alert "Backup $STAMP failed at line $LINENO. See: journalctl -u common-act-backup"' ERR

echo "dumping the database"
./ops/compose.sh exec -T db pg_dump --format=custom --no-owner \
    -U "$POSTGRES_USER" -d "$POSTGRES_DB" > "$WORK/database.dump"

echo "archiving attachments"
docker run --rm \
    -v common-act_attachments:/attachments:ro \
    -v "$WORK":/out \
    debian:bookworm-slim tar -C /attachments -cf /out/attachments.tar .

echo "encrypting"
tar -C "$WORK" -cf - database.dump attachments.tar \
    | age --encrypt --recipient "$BACKUP_AGE_RECIPIENT" > "$WORK/$ARCHIVE"

echo "uploading"
rclone copyto "$WORK/$ARCHIVE" "backups:$BACKUP_BUCKET/daily/$ARCHIVE"
if [[ "$(date -u +%d)" == "01" ]]; then
    rclone copyto "$WORK/$ARCHIVE" "backups:$BACKUP_BUCKET/monthly/$ARCHIVE"
fi

echo "applying retention"
rclone delete --min-age 31d "backups:$BACKUP_BUCKET/daily"
rclone delete --min-age 366d "backups:$BACKUP_BUCKET/monthly"

echo "recording the backup"
./ops/compose.sh exec -T app common-act admin backup-done
if [[ -n "${BACKUP_HEARTBEAT_URL:-}" ]]; then
    curl --silent --show-error --fail --max-time 10 --retry 3 --output /dev/null "$BACKUP_HEARTBEAT_URL" \
        || echo "cannot ping the backup heartbeat: check BACKUP_HEARTBEAT_URL in .env" >&2
fi

echo "backup $ARCHIVE done"
