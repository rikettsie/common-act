# Running your own instance

Common Act is hosted by its association at commonact.fr, free of charge for communities that ask. If you would rather run your own instance (for your building, your association or several communities), this guide gives the outline. The full, step-by-step checklist the association follows is [`ops/provisioning.md`](../ops/provisioning.md).

The AGPL asks you to offer your users the source code of the version you run: set `SOURCE_CODE_URL` (see below). If you modify it, please also read [`TRADEMARKS.md`](../TRADEMARKS.md).

## What you need

- A small Linux server (2 vCPU, 4 GB of RAM are plenty) with Docker; the scripts expect Debian or Ubuntu.
- A domain whose DNS can be changed **through an API** supported by Caddy, for the wildcard certificate that covers every community's subdomain: see the providers at <https://github.com/caddy-dns>.
- An SMTP provider to send emails, with your domain verified (SPF, DKIM, DMARC).
- Optionally, an S3-compatible bucket for encrypted backups, and an account with a heartbeat service (such as Healthchecks.io).

## Setting it up

1. **DNS:** `A`/`AAAA` records for your domain and `*.your-domain` to the server.
2. **Server:** run `ops/bootstrap.sh` on it (`ssh … 'sudo bash -s' < ops/bootstrap.sh`), then give your SSH key to the `deploy` user.
3. **Your DNS provider:** commonact.fr uses Infomaniak. With another provider, build Caddy with its module by setting `CADDY_DNS_MODULE` (for instance `github.com/caddy-dns/cloudflare`) in the server's `.env`, and adapt the `dns` line of `ops/caddy/Caddyfile` and the token variable in `compose.prod.yaml` to that module's documentation.
4. **Configuration:** copy `ops/server.env.example` to `/srv/common-act/.env` on the server and fill it in. Each variable says whether it is required. Set `SOURCE_CODE_URL` to the repository of the version you run.
5. **First release:** from your machine, `just image vX.Y.Z` then `just deploy vX.Y.Z` (with `DEPLOY_HOST` set, see `ops/provisioning.md` §2).

## Administration

Platform administration happens on the command line (`just admin-prod …`, see the README):

```sh
just admin-prod grant you@example.org --first-name … --last-name …
just admin-prod set-publisher --name … --director … --email … --host "…" \
  --processor "Your host, in its country: hosting" \
  --processor "Your email provider, in its country: sending emails" --as you@example.org
just admin-prod create-community … --as you@example.org
just admin-prod set-data-controller --community … --name … --email … --as you@example.org
```

`set-publisher` fills in your legal notice and names your technical providers in the privacy notices. Until it is set, those pages say so instead of naming anyone.

If you host communities other than your own, you become their **processor** under the GDPR (article 28): sign a processing agreement with each of them. [`docs/sous-traitance.md`](sous-traitance.md) is a template, to have reviewed.

## Updates

Releases are tagged on GitHub (`vX.Y.Z`, with a changelog). To update: `git pull --tags`, `just image vX.Y.Z`, `just deploy vX.Y.Z`. Migrations stay compatible with the previous release, so `just rollback` remains possible.
