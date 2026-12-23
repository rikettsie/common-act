# Provisioning checklist

One-time steps to prepare production. No real value belongs in this file or
anywhere in the repository: secrets live in the server's `.env` and in the
maintainer's local configuration.

## 1. Infomaniak

- [ ] Order a VPS (2 vCPU, 4 GB of RAM and 60 GB of disk are plenty for the
      pilot) in Switzerland, with **Debian 13** (Debian 12 is oldstable).
- [ ] Add your SSH public key to the VPS's initial user (`debian`); connect
      with the **private** key (`ssh -i ~/.ssh/<key>`, never the `.pub`).
- [ ] Domain `commonact.fr` registered at Infomaniak, with its DNS zone there.
- [ ] DNS records:
  - `A`  `commonact.fr`   → VPS IPv4
  - `A`  `*.commonact.fr` → VPS IPv4 (one wildcard covers every community)
  - `AAAA` for both if the VPS has IPv6
  - SPF, DKIM and DMARC for the email provider (once chosen, ticket 0010)
- [ ] An Infomaniak API token for Caddy's DNS-01 challenge (wildcard
      certificate), created in the Manager at
      <https://manager.infomaniak.com/v3/infomaniak-api> with these scopes
      only: `domain:read`, `dns:read`, `dns:write`. It goes in the server's
      `.env` (`INFOMANIAK_API_TOKEN`), nowhere else.
- [ ] An Object Storage bucket (S3-compatible) for backups, in the EU or
      Switzerland, **at another provider than the VPS** (if the Infomaniak
      account is locked or an incident strikes it, the backups must survive),
      with credentials limited to that bucket. Backups are encrypted with
      `age` before they leave the server, so the provider never reads them.

## 2. Backup encryption key

- [ ] On your own machine: `age-keygen -o common-act-backup.key`.
- [ ] Keep `common-act-backup.key` **off the server**, plus a second copy in a
      safe place (password manager, offline storage). Without it, backups
      cannot be restored.
- [ ] Copy only the public key (`age1…`) into the server's `.env`
      (`BACKUP_AGE_RECIPIENT`).

## 3. Server

- [ ] Run the bootstrap (idempotent, safe to re-run):
      `ssh <admin>@<vps> 'sudo bash -s' < ops/bootstrap.sh`
- [ ] Add your SSH key to the `deploy` user, and check you can log in as `deploy`.
- [ ] Fill `/srv/common-act/.env` from `ops/server.env.example`.
- [ ] Community redirect domains (if any) go in
      `/srv/common-act/caddy/sites.d/*.caddy`, outside the repository.

## 4. Your machine

- [ ] An SSH alias for the server in `~/.ssh/config`, since the deploy
      scripts call `ssh "$DEPLOY_HOST"` without `-i`:
      ```
      Host commonact
          HostName <vps ip>
          User deploy
          IdentityFile ~/.ssh/<private key>
          IdentitiesOnly yes
      ```
      Check it with `ssh commonact 'docker ps'`.
- [ ] In your local `.env`: `DEPLOY_HOST=commonact`.
- [ ] For `just restore-test`: an rclone remote named `common-act-backups`
      pointing to the bucket, and `BACKUP_AGE_KEY` set to the path of the
      private key.

## 5. First deployment

- [ ] Tag a release (merge the release-please PR), then:
      `just image vX.Y.Z` and `just deploy vX.Y.Z`.
- [ ] Run `just backup-now`, then `just restore-test`: a backup counts only
      once it has been restored.
- [ ] Alerts: set `ALERT_TO` to your own address in `.env`. Alerts about
      failed jobs go through the application's SMTP server, at most one an
      hour; they hold job kinds, counts and errors stripped of addresses,
      never members' data. Check the setup with `just admin-prod status`.
- [ ] Heartbeat (recommended): it is what tells you the server is down, or
      that emails fail (an email alert would fail too). With a free account
      at Healthchecks.io (or any service that receives HTTP pings):
  - a check « common act » with a period of 5 minutes and a grace of
    10 minutes; put its ping URL in `HEARTBEAT_URL`;
  - a check « common act backup » with a period of 1 day and a grace of
    2 hours; put its ping URL in `BACKUP_HEARTBEAT_URL`;
  - its notifications go to your address. The `common-act-heartbeat` timer
    (`ops/bootstrap.sh`) pings every 5 minutes, and `/fail` when
    `admin check` finds a problem; `ops/backup.sh` pings after each backup.
- [ ] On a server bootstrapped before 0039, run `ops/bootstrap.sh` again: it
      adds the heartbeat timer and the 6-month journald retention.
