# Provisioning and deployment guide

How to set up production and deploy to it, in order. No real value belongs in
this file or anywhere in the repository: secrets live in the server's `.env`
and in the maintainer's local configuration.

**How deployment works.** Everything runs from the maintainer's machine. The
app image is built locally from a release tag (`just image`), then copied to
the server over SSH with the configuration of that tag (`just deploy`). The
server needs neither the source code nor access to GitHub, and there is no
image registry.

## 1. Accounts and DNS

- [ ] **VPS** at Infomaniak, in Switzerland, with **Debian 13**. 2 vCPU, 4 GB
      of RAM and 60 GB of disk are plenty for the pilot. Give it your SSH
      public key for its initial user (`debian`); connect with the
      **private** key (`ssh -i ~/.ssh/<key>`, never the `.pub`).
- [ ] **Firewall in the Infomaniak Manager.** The provider's firewall sits in
      front of the server and lets only SSH in by default. Add inbound rules
      for **TCP 80** and **TCP 443** (UDP 443 too for HTTP/3) from any source,
      IPv4 and IPv6, and keep the SSH rule. Without them the site does not
      answer at all, while SSH works.
- [ ] **Domain** `commonact.fr` at Infomaniak, with these DNS records:
  - `A` for `commonact.fr` and for `*.commonact.fr` → the VPS IPv4 (the
    wildcard covers every community);
  - `AAAA` for both → the VPS IPv6;
  - the email provider's SPF, DKIM and DMARC records (section 3).
- [ ] **Infomaniak API token** for Caddy's DNS-01 challenge (wildcard
      certificate), created in the Manager at
      <https://manager.infomaniak.com/v3/infomaniak-api> with these scopes
      only: `domain:read`, `dns:read`, `dns:write`. Prefer a long or unlimited
      validity: an expired token silently blocks certificate renewal. It goes
      in the server's `.env` (`INFOMANIAK_API_TOKEN`), nowhere else.

## 2. The server

- [ ] Run the bootstrap from the repository, on your machine. It is
      idempotent, so it is safe to run again:
      ```sh
      ssh -i ~/.ssh/<key> debian@<vps> 'sudo bash -s' < ops/bootstrap.sh
      ```
      It installs Docker, a firewall (`ufw`: SSH, HTTP, HTTPS), automatic
      security updates, the `deploy` user, the backup and heartbeat timers,
      and keeps the logs for 6 months. It also turns off password and root
      logins: keep your session open until the next step works.
- [ ] Give your key to the `deploy` user, whose `authorized_keys` starts empty,
      then check:
      ```sh
      ssh -i ~/.ssh/<key> debian@<vps> 'sudo cp ~/.ssh/authorized_keys /home/deploy/.ssh/ && sudo chown deploy: /home/deploy/.ssh/authorized_keys'
      ssh -i ~/.ssh/<key> deploy@<vps> 'docker ps'
      ```
      `/srv/common-act` belongs to `deploy`: as `debian` you cannot enter it.
- [ ] On your machine, an SSH alias in `~/.ssh/config`, since the deploy
      scripts call `ssh "$DEPLOY_HOST"` without `-i`:
      ```
      Host commonact
          HostName <vps ip>
          User deploy
          IdentityFile ~/.ssh/<key>
          IdentitiesOnly yes
      ```
      Then `DEPLOY_HOST=commonact` in your local `.env` (the one in the
      repository folder, not the server's). Check it with
      `ssh commonact 'docker ps'`.
- [ ] Create the server's `.env` from the example, and fill it as sections 3
      to 5 give you the values (each variable is explained in the example):
      ```sh
      scp ops/server.env.example commonact:/srv/common-act/.env.example
      ssh -t commonact 'cd /srv/common-act && cp .env.example .env && chmod 600 .env && nano .env'
      ```
      Generate both database passwords on your machine with
      `openssl rand -hex 32` (hex: they go into connection URLs).
      `POSTGRES_PASSWORD` must not change after the first deployment.
      Community redirect domains, if any, are set with `just redirect-prod`
      (section 7); their files live in `/srv/common-act/caddy/sites.d/`,
      outside the repository.

## 3. Email (Scaleway TEM)

One transactional provider sends every email: members' emails and the
operator's alerts.

- [ ] Add the domain `commonact.fr` in Scaleway Transactional Email, then add
      the SPF, DKIM and DMARC records it gives in the Infomaniak DNS, and wait
      until the domain is verified.
- [ ] **A domain has only one SPF record.** If one exists already (for an
      Infomaniak mailbox, say), merge the `include:` of both providers into
      that single TXT record, such as
      `v=spf1 include:<provider A> include:<provider B> -all`. Two SPF records
      invalidate each other, and emails end up in spam.
- [ ] Create SMTP credentials (an API key limited to TEM) and write
      `SMTP_URL` in the plain form `smtps://<user>:<password>@<host>:465`.
      The sender (`MAIL_FROM_ADDRESS`) can be any address of the verified
      domain; it does not need a mailbox.

## 4. Backups (optional)

Backups are **off** while `RCLONE_CONFIG_BACKUPS_ENDPOINT` is empty in the
server's `.env`: `ops/backup.sh` then does nothing, and `just deploy` goes on
without a backup. Then nothing protects the data if the server is lost or a
migration goes wrong. Turn them on before real data comes in (the pilot,
ticket 0040).

- [ ] On your machine, the encryption key:
      ```sh
      mkdir -p ~/.config/common-act && chmod 700 ~/.config/common-act
      age-keygen -o ~/.config/common-act/common-act-backup.key
      ```
      The printed `Public key: age1…` goes in the server's `.env`
      (`BACKUP_AGE_RECIPIENT`). The key file never goes on the server: keep a
      second copy in your password manager, since without it no backup can
      be restored. Set `BACKUP_AGE_KEY` to its path in your local `.env`.
- [ ] An Object Storage bucket (S3-compatible), private, in the EU or
      Switzerland, **at another provider than the VPS**: if the Infomaniak
      account is locked or an incident strikes it, the backups must survive.
      Scaleway Object Storage fits, in the same account as TEM. Create an API
      key limited to Object Storage and fill the `RCLONE_CONFIG_BACKUPS_*`
      and `BACKUP_BUCKET` variables (the example shows Scaleway's values;
      check the endpoint on the bucket's page). Backups are encrypted before
      they leave the server, so the provider never reads them.
- [ ] For `just restore-test`, on your machine: an rclone remote named
      `common-act-backups` pointing to the same bucket.

## 5. Alerts and heartbeat

- [ ] `ALERT_TO`: your own address. Alerts about failed jobs and backups go
      through the application's SMTP server, at most one an hour; they hold
      job kinds, counts and errors stripped of addresses, never members'
      data.
- [ ] Heartbeat (recommended): it is what tells you the server is down, or
      that emails fail (an email alert would fail too). With a free account
      at Healthchecks.io (or any service that receives HTTP pings), with your
      address for its notifications:
  - a check « common act » with a period of 5 minutes and a grace of
    10 minutes; its ping URL goes in `HEARTBEAT_URL`;
  - a check « common act backup » with a period of 1 day and a grace of
    2 hours; its ping URL goes in `BACKUP_HEARTBEAT_URL`.

  The `common-act-heartbeat` timer pings every 5 minutes while all is well,
  and `/fail` when `admin check` finds a problem; `ops/backup.sh` pings after
  each backup.

## 6. Deploying

- [ ] Merge the release-please PR: merging it creates the tag `vX.Y.Z` (merging
      a feature only opens or updates that PR). Then:
      ```sh
      git pull --tags
      just image vX.Y.Z     # builds from the tag, never from your working copy
      just deploy vX.Y.Z    # copy, back up, migrate, start, health check; rolls back on failure
      ```
      It ends with `vX.Y.Z is live`.
- [ ] Check from your machine:
      ```sh
      curl -sS https://commonact.fr/health                    # ok X.Y.Z
      curl -sS -o /dev/null -w '%{http_code}\n' https://demo.commonact.fr/health   # 200: the wildcard works
      just admin-prod status
      ```
      Caddy may take a minute or two to get the certificates on the first
      deployment.
- [ ] After the first deployment: `just backup-now`, then `just restore-test`.
      A backup counts only once it has been restored.
- [ ] After any change to the server's `.env`, restart the app so it reads it:
      `ssh commonact '/srv/common-act/ops/compose.sh up -d app'`.

Day to day: `just logs` follows the app's logs, `just rollback` starts the
previous release again, `just admin-prod status` sums up the job queue, the
last sweep and the last backup.

## 7. A community's own domain (redirect)

A community may want an address of its own, easy to remember on a poster
in the hall, such as `example-building.fr`. It **redirects permanently** to
its subdomain, path included: `example-building.fr/decisions` leads to
`https://<subdomain>.commonact.fr/decisions`. The app and every link in
emails stay on `commonact.fr`, so if the domain ever lapses, only the
redirect stops: no link we sent points to it.

- [ ] The domain is bought by the association or the syndicat, not by a
      person, so that it outlives changes on the CS, with **automatic
      renewal**.
- [ ] At its registrar, DNS records for the domain and its `www`:
      `A` → the VPS IPv4, `AAAA` → the VPS IPv6.
- [ ] Once the DNS answers, from your machine:
      ```sh
      just redirect-prod add <subdomain> example-building.fr          # adds www. too
      just redirect-prod add <subdomain> example-building.fr example-building-long.fr
      just redirect-prod list
      just redirect-prod remove example-building.fr
      ```
      The script writes the Caddy file, **validates Caddy's configuration
      and reloads it only if it is valid**; otherwise it undoes the change.
      Caddy gets the domain's certificate by itself, through port 80.
- [ ] Check: `curl -sI https://example-building.fr | head -3` answers `308`,
      with a `Location` on the subdomain.
- [ ] Real domains never go in the repository: they identify a building.

## Troubleshooting

| Symptom | Likely cause |
|---|---|
| `Permission denied (publickey)` during `just deploy` | `DEPLOY_HOST` is not the SSH alias, so your key is not offered; or the key was not copied for `deploy` (section 2). |
| `rsync: command not found` | A server bootstrapped before rsync was added: run `ops/bootstrap.sh` again. |
| `curl` hangs; ports 80 and 443 do not answer, SSH does | The Infomaniak firewall (section 1). |
| Certificate error that lasts | `ssh commonact '/srv/common-act/ops/compose.sh logs caddy --tail 50'`: usually the API token or its scopes. |
| `just deploy` stops on an rclone error (`no such host`, `change-me`) | Backup variables left at placeholder values: fill them, or empty `RCLONE_CONFIG_BACKUPS_ENDPOINT` to turn backups off (section 4). |
| No email arrives | `SMTP_URL`, or the domain not verified at the provider; `just admin-prod status` lists the dead email jobs. |
| On a server bootstrapped before 0039 | Run `ops/bootstrap.sh` again: it adds the heartbeat timer and the 6-month journald retention. |
