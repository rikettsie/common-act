# Common Act

[![CI](https://github.com/rikettsie/common-act/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/rikettsie/common-act/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/rikettsie/common-act?sort=semver)](https://github.com/rikettsie/common-act/releases)
[![License: AGPL-3.0-or-later](https://img.shields.io/badge/license-AGPL--3.0--or--later-blue)](LICENSE)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="static/brand/logo-dark.svg">
  <img src="static/brand/logo.svg" alt="Common Act logo: two raised hands under a roof" width="140" align="right">
</picture>

**A web app that helps the co-owners of a building decide together, and see their decisions through.**

*« Décider ensemble, agir en commun »*: decide together, act as one.

## Why

In a French condominium, everyday problems such as a broken light, a leak, keys to renew or a rule not being respected are discussed over email or WhatsApp groups. These conversations are scattered and never converge: nobody knows whether an agreement was reached, whether the property manager was told, or whether anything was done. Topics get lost between two general meetings.

Common Act gives these conversations what they lack: a **clear decision**, followed by an **action tracked to completion**.

## How it works

1. A co-owner **opens a subject**, with photos or documents, and can propose a solution.
2. The **co-owners' board** validates it. It becomes visible to everyone, or only to invited people if it is private.
3. Co-owners discuss, then **vote**. Votes are weighted by ownership shares, and a proposal passes with a majority of the shares cast.
4. The board **certifies the result**.
5. An adopted decision is **handed to the property manager**, who acknowledges it and reports when it is done, even without logging in.
6. Every decision is kept in a **register**, useful for follow-up and for preparing the general meeting.

Votes can be cast in one click from an email. No passwords: you sign in with a link sent by email.

## Principles

- **Volunteer-run**, by and for the co-owners.
- **Light on data**: hosted in France, no tracking, no ads.
- **Transparent**: results, certifications and deadline changes are visible and logged.
- **No single person decides**: results are certified by a majority of the co-owners' board.

## French context and terminology

Common Act is built for French condominiums (*copropriétés*), which follow a specific legal framework (the law of 10 July 1965). The app keeps the French terms in its interface; this glossary maps them to the English used in this repository.

| French | English in this repo | What it is |
|---|---|---|
| *copropriété* | condominium | A building divided into lots owned by different people, with shared common areas. |
| *copropriétaire* | co-owner | The owner of one or more lots. |
| *lot* | lot | A unit (flat, cellar, parking space…) plus its share of the common areas. |
| *tantièmes* | ownership shares | Each lot's share of the common areas, set in the building regulations. Votes are weighted by them. |
| *syndicat des copropriétaires* | association of co-owners | The legal entity formed by all co-owners. |
| *assemblée générale (AG)* | general meeting | The meeting, at least yearly, where binding decisions are voted. |
| *conseil syndical (CS)* | co-owners' board | Co-owners elected by the general meeting to assist and oversee the property manager. In Common Act, its members moderate subjects and certify results. |
| *syndic* | property manager | The professional (or volunteer) agent who manages the building and carries out decisions. In Common Act, the property manager receives decisions but does not vote. |
| *règlement de copropriété* | building regulations | The founding document listing lots, ownership shares and rules. |
| *procès-verbal (PV) d'AG* | general meeting minutes | The official record of the general meeting's decisions. |

**What Common Act is not:** it does not replace the general meeting. Decisions that legally require a general meeting vote (works on common areas, for example) are prepared and agreed in Common Act, then put on the meeting's agenda. Everyday matters within the remit of the board and the property manager can be decided and carried out directly.

## Status

Alpha, preparing a pilot in a building of about thirty households. Not usable yet.

## Stack

- **Rust**: a single binary serving the web app and running background work.
- **PostgreSQL**: the only datastore. It enforces the business invariants (constraints, a few triggers) and also holds the job queue.
- **Background jobs**: a tokio worker inside the same binary processes a queue stored in PostgreSQL (`FOR UPDATE SKIP LOCKED`, with retries). Jobs are inserted in the same transaction as the change that causes them, so an email is never sent for a change that was rolled back. A per-minute sweeper handles deadlines, reminders and the daily digest.
- **Server-rendered HTML** with a little htmx; no frontend build step.
- **Hosting**: one VPS at Infomaniak in Switzerland (a country the EU deems adequate for personal data), with Docker Compose and Caddy.

## Development

### Prerequisites

- Rust (stable, see `rust-version` in `Cargo.toml`)
- Docker with Docker Compose
- [`just`](https://github.com/casey/just) (`cargo install just`)
- [`sqlx-cli`](https://github.com/launchbadge/sqlx/tree/main/sqlx-cli), only to refresh query data (`cargo install sqlx-cli --no-default-features --features postgres,rustls`)

### First run

```sh
cp .env.example .env    # fictional development values
just up                 # build and start app, PostgreSQL, Mailpit and Caddy
just seed               # load the fictional « Résidence Démo »
```

Then open <https://demo.localhost:8443/health> (the certificate comes from Caddy's local authority). Emails sent by the app are caught by Mailpit at <http://localhost:8025>; none leave your machine.

### Working on the code

Building in Docker is slow, so for day-to-day work run only the services in Docker and the app on the host:

```sh
just services   # PostgreSQL and Mailpit
just migrate    # apply migrations
just run        # cargo run
just test       # cargo test, against a fresh database per test
just check      # format, lints, tests and docs, as CI does
just coverage   # lines no test reaches (needs cargo-llvm-cov)
```

After changing a SQL query, run `just prepare` and commit the updated `.sqlx/` directory: builds use it to check queries without a database.

### Platform administration

Communities are opened from the command line, by platform administrators. `just admin …` runs a command against your local database (it loads `.env`); `just admin-prod …` runs it on the production server over SSH (`DEPLOY_HOST`).

| Command | What it does |
|---|---|
| `admin grant <email> [--first-name … --last-name …]` | Makes someone a platform administrator, creating the account if needed (names required then). |
| `admin revoke <email>` | Removes someone from the platform administrators. |
| `admin create-community --name … --address … --postcode … --city … --cs-email … --cs-first-name … --cs-last-name … --cs-ag-date YYYY-MM-DD --as <admin email> [--subdomain …] [--yes]` | Opens a community with its first CS member, designated by the general assembly of `--cs-ag-date`. Without `--yes`, only shows a preview, including the suggested subdomain. |
| `admin set-data-controller --community <subdomain> --name … --email … --as <admin email>` | Names who answers for the community's personal data (GDPR), shown in invitations and on the privacy notice. |
| `admin suspend-community --community <subdomain> --as <admin email> [--yes]` | Pauses a community: it sends no email but login links, its polls do not close, and its pages can be read but not changed. |
| `admin resume-community --community <subdomain> --as <admin email> [--yes]` | Resumes it; its open polls and pending CS motions get the days of the pause back. |
| `admin set-publisher --name … [--address …] [--rna W…] --director … --email … --host "…" [--processor "…"]… --as <admin email> [--yes]` | Sets who publishes the platform, shown on the legal notice (`/legal`) and, for the contact address, on the home page of the bare domain. Each `--processor` names a technical provider (host, email sending…) in the privacy notices; without any, they name the roles only. Real values live only in the production database. Without `--yes`, only shows the current and new values. |
| `admin status` | Shows the job queue, the jobs that died in the last 7 days, the last sweep and the last backup. |
| `admin check` | Exits with an error if something is wrong (sweeper late, jobs dying, retrying or stalled); run every 5 minutes by the server's heartbeat timer. |
| `admin anonymize <email> --as <admin email> [--yes]` | Erases someone's account on a request received by email (GDPR): their personal data is anonymized, their household's votes and their comments stay. Without `--yes`, only shows how many memberships it would retire. Members can also do it themselves from their household page. |

Administrators are recorded in the database, not in the configuration. To start, grant yourself the role once, then open a community:

```sh
just admin grant you@example.org --first-name Ada --last-name Lovelace
just admin create-community --name "Résidence Les Tilleuls" --address "12 rue des Tilleuls" \
  --postcode 75011 --city Paris --cs-email cs@example.org --cs-first-name Paul \
  --cs-last-name Président --cs-ag-date 2026-06-01 --as you@example.org        # preview
# … the same with --yes to create it
just admin set-data-controller --community tilleuls-paris \
  --name "Paul Président, président du conseil syndical" --email cs@example.org --as you@example.org
```

Being a platform administrator gives access to no community: it only lets you run these commands. To sign in to a community, use the address of one of its members, such as the first CS member given with `--cs-email`, on that community's `/login` page; links are only sent to members.

`--as` records which administrator acted; it is not a password. Anyone who can run these commands can already reach the server and its database. Every command prints its full options with `--help`, e.g. `just admin create-community --help`.

## Deployment

Production runs on one VPS with Docker Compose: PostgreSQL, the app, and Caddy for HTTPS (one wildcard certificate for every community's subdomain). Everything runs from the maintainer's machine: the image is built locally from a release tag, then copied to the server over SSH with that tag's configuration. There is no image registry, and the server needs neither the source code nor access to GitHub.

The first setup (accounts, DNS, firewall, server bootstrap, email provider, backups, alerts) is a step-by-step guide in [`ops/provisioning.md`](ops/provisioning.md). Every server variable is listed and explained in [`ops/server.env.example`](ops/server.env.example); your local `.env` only needs `DEPLOY_HOST` and `BACKUP_AGE_KEY` (see [`.env.example`](.env.example)).

Releasing and deploying a version:

```sh
# merge the release-please PR on GitHub: that creates the tag vX.Y.Z
git pull --tags
just image vX.Y.Z      # build the image from the tag
just deploy vX.Y.Z     # copy, back up, migrate, start, check health; rolls back on failure
```

| Recipe | What it does |
|---|---|
| `just rollback` | Starts the previous release again. |
| `just logs` | Follows the production app's logs. |
| `just admin-prod status` | Job queue, recent dead jobs, last sweep and last backup. |
| `just backup-now` / `just restore-test` | Backs up now; restores the latest backup into a throwaway local database. |
| `just psql-prod` | A psql shell on the production database. |
| `just redirect-prod add <subdomain> <domain>… / remove <domain> / list` | Redirects a community's own domain (and its `www.`) to its subdomain; the Caddy configuration is validated before each reload. See `ops/provisioning.md` §7. |
| `just lint-ops` | Shellcheck on `ops/*.sh` and validation of both compose files, as CI does. |

## Contributing

Contributions are welcome: see [`CONTRIBUTING.md`](CONTRIBUTING.md) and the [code of conduct](CODE_OF_CONDUCT.md). To run your own instance, see [`docs/self-hosting.md`](docs/self-hosting.md). To report a security issue, please do not open a public issue: see [`SECURITY.md`](SECURITY.md).

## License

Common Act is free software, under the [GNU Affero General Public License v3.0 or later](LICENSE) (AGPL-3.0-or-later). You may use, study, modify and share it; if you run a modified version as an online service, you must offer its source code to its users, for instance with the `SOURCE_CODE_URL` setting, which shows a link at the bottom of every page.

The name « Common Act » and its logo are not covered by the licence: see [`TRADEMARKS.md`](TRADEMARKS.md).
