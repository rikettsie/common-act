#!/usr/bin/env bash
# Prepares a fresh Debian/Ubuntu VPS for common act. Idempotent: running it
# again changes nothing that is already in place.
#
# Usage, from your machine:
#   ssh <admin>@<vps> 'sudo bash -s' < ops/bootstrap.sh
set -euo pipefail

readonly DEPLOY_USER=deploy
readonly APP_DIR=/srv/common-act

log() { printf '\n==> %s\n' "$*"; }

if [[ $EUID -ne 0 ]]; then
    echo "run as root (through sudo)" >&2
    exit 1
fi

# shellcheck source=/dev/null
. /etc/os-release
case "$ID" in
    debian | ubuntu) ;;
    *) echo "unsupported distribution: $ID" >&2; exit 1 ;;
esac

export DEBIAN_FRONTEND=noninteractive

log "System packages"
apt-get update -q
apt-get install -y -q ca-certificates curl gnupg ufw unattended-upgrades age rclone rsync

log "Automatic security updates"
dpkg-reconfigure -f noninteractive unattended-upgrades

log "Docker (official repository)"
if ! command -v docker >/dev/null 2>&1; then
    install -m 0755 -d /etc/apt/keyrings
    curl -fsSL "https://download.docker.com/linux/$ID/gpg" -o /etc/apt/keyrings/docker.asc
    chmod a+r /etc/apt/keyrings/docker.asc
    echo "deb [arch=$(dpkg --print-architecture) signed-by=/etc/apt/keyrings/docker.asc] https://download.docker.com/linux/$ID $VERSION_CODENAME stable" \
        > /etc/apt/sources.list.d/docker.list
    apt-get update -q
    apt-get install -y -q docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin
fi
systemctl enable --now docker

log "Deploy user"
if ! id "$DEPLOY_USER" >/dev/null 2>&1; then
    useradd --create-home --shell /bin/bash "$DEPLOY_USER"
fi
usermod -aG docker "$DEPLOY_USER"
install -d -m 0700 -o "$DEPLOY_USER" -g "$DEPLOY_USER" "/home/$DEPLOY_USER/.ssh"
touch "/home/$DEPLOY_USER/.ssh/authorized_keys"
chown "$DEPLOY_USER:$DEPLOY_USER" "/home/$DEPLOY_USER/.ssh/authorized_keys"
chmod 0600 "/home/$DEPLOY_USER/.ssh/authorized_keys"

log "SSH: keys only, no root login"
cat > /etc/ssh/sshd_config.d/10-common-act.conf <<'EOF'
PasswordAuthentication no
KbdInteractiveAuthentication no
PermitRootLogin no
EOF
sshd -t
systemctl reload ssh 2>/dev/null || systemctl reload sshd

log "Firewall: SSH, HTTP and HTTPS only"
ufw default deny incoming
ufw default allow outgoing
ufw allow 22/tcp
ufw allow 80/tcp
ufw allow 443/tcp
ufw --force enable

log "Application directories"
install -d -m 0750 -o "$DEPLOY_USER" -g "$DEPLOY_USER" "$APP_DIR"
install -d -m 0750 -o "$DEPLOY_USER" -g "$DEPLOY_USER" "$APP_DIR/caddy/sites.d"
install -d -m 0750 -o "$DEPLOY_USER" -g "$DEPLOY_USER" "$APP_DIR/backups"
if [[ ! -f "$APP_DIR/.env" ]]; then
    install -m 0600 -o "$DEPLOY_USER" -g "$DEPLOY_USER" /dev/null "$APP_DIR/.env"
fi

log "Nightly backup timer"
cat > /etc/systemd/system/common-act-backup.service <<EOF
[Unit]
Description=common act nightly backup
After=docker.service
Requires=docker.service

[Service]
Type=oneshot
User=$DEPLOY_USER
WorkingDirectory=$APP_DIR
ExecStart=$APP_DIR/ops/backup.sh
EOF
cat > /etc/systemd/system/common-act-backup.timer <<'EOF'
[Unit]
Description=Run the common act backup every night

[Timer]
OnCalendar=*-*-* 03:15:00 Europe/Paris
RandomizedDelaySec=10min
Persistent=true

[Install]
WantedBy=timers.target
EOF

log "Heartbeat timer (pings HEARTBEAT_URL while all is well, see ops/provisioning.md)"
cat > /etc/systemd/system/common-act-heartbeat.service <<EOF
[Unit]
Description=common act heartbeat
After=docker.service
Requires=docker.service

[Service]
Type=oneshot
User=$DEPLOY_USER
WorkingDirectory=$APP_DIR
ExecStart=$APP_DIR/ops/heartbeat.sh
EOF
cat > /etc/systemd/system/common-act-heartbeat.timer <<'EOF'
[Unit]
Description=Ping the common act heartbeat every 5 minutes

[Timer]
OnBootSec=5min
OnUnitActiveSec=5min

[Install]
WantedBy=timers.target
EOF
systemctl daemon-reload
systemctl enable --now common-act-backup.timer common-act-heartbeat.timer

log "Logs: journald, kept 6 months (gdpr.md)"
install -d /etc/systemd/journald.conf.d
cat > /etc/systemd/journald.conf.d/common-act.conf <<'EOF'
[Journal]
Storage=persistent
MaxRetentionSec=6month
SystemMaxUse=2G
EOF
systemctl restart systemd-journald

log "Done. Next steps (ops/provisioning.md):"
echo "  - add your SSH public key to /home/$DEPLOY_USER/.ssh/authorized_keys"
echo "  - fill $APP_DIR/.env from ops/server.env.example"
echo "  - deploy from your machine: just deploy vX.Y.Z"
