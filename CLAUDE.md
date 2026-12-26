# Common Act — project instructions

These are the standards for this repository, for every contributor and every AI assistant. They are self-contained: they don't rely on anyone's personal configuration. Personal preferences belong in a git-ignored `CLAUDE.local.md` or in your own global settings, never in this file.

## Context

- Common Act is a **web application**, not a published library: a Rust crate (library target + binary), server-rendered HTML, PostgreSQL.
- Product decisions, the database schema, GDPR notes and email specs are not in this repository yet; they will be added under `docs/`. Until then, ask the maintainers, and if the code and those notes disagree, flag it rather than picking one.
- The repository is public, history included: never commit real data (building names, owners' names, addresses, lots, tantièmes) or secrets. Test data is fictional (`@example.test`, « Résidence Démo »).
- Values that are real or belong to one instance (the publisher, a community's data controller, the host and the technical providers, the source code URL) are set in production, by `admin` commands or environment variables, never written in code, templates or docs.

## Architecture

- **Vertical slices:** each feature has its module (`src/subjects/`, `src/polls/`, `src/cs/`, `src/gdpr/`…) holding its handlers, views and rules; `src/domain/` holds pure types shared by several.
- **Handler shape:** resolve the viewer → load only what they may see (the SQL function `can_see_subject` for subjects) → check a `may_*` predicate → one transaction for the change, its history event and its queued emails.
- **History is append-only:** the app's database role has no UPDATE or DELETE on history tables, and a migration adding one must revoke them explicitly.
- **Jobs:** one line per job in the `jobs!` macro (`src/jobs/job.rs`). Payloads hold IDs, never email addresses; recipients are resolved when the job runs.

## Language

- Code, identifiers, comments, commit messages and this repository's docs: **English**.
- URL paths and route names: **English** (`/login`, `/privacy`), even though page text is French.
- User-facing text (pages, emails): **French**.
- The product name is written **Common Act**, with capitals and in roman (no italics), in text and docs; on web pages, wrap it in `<span class="brand-name">` so it shows in the heading font. Technical names stay lowercase (`common-act`, `common_act`).
- Database tables and columns: English, `snake_case`.
- French text uses the vouvoiement and plain words: co-owners of every age read it.

## General principles

- Readable in six months beats clever today. Optimize for the next reader.
- Explicit over implicit: name things for what they are, not how they work internally.
- Small, focused functions. If a function needs a comment to explain *what* it does, it needs a better name or a split.
- Comments explain *why*, never *what*. Delete comments that restate the code.
- No dead code, commented-out blocks or "we might need this later" stubs.
- Make the smallest reasonable change for the goal. Don't refactor unrelated code in the same change; flag it instead.
- Never silently swallow errors: handle them or propagate them with context.

## Rust

### Style

- `rustfmt` defaults; don't propose style deviations `rustfmt` would revert.
- Follow `clippy`, unless there is a documented reason not to (as a comment next to the `allow`).
- Prefer iterator chains (`map`, `filter`, `collect`) over manual loops when clarity is equal or better.
- **Exhaustive `match`**: no `_ =>` catch-all unless the default is genuinely "do nothing". This matters most on status enums (`SubjectStatus`, `PollStatus`…): adding a status must force every use site to be revisited.

### Types and ownership

- **Newtypes for every identifier and domain value** (`SubjectId`, `PollId`, `MembershipId`, `CommunityId`, `Tantiemes`, `Subdomain`…), with `#[sqlx(transparent)]` where they map to a column. Constructors validate: a `Subdomain` can only exist already normalized.
- Prefer borrowing over cloning. If a clone isn't obviously needed, say why in a comment.
- No `#[non_exhaustive]`: no external crate consumes our types, and the attribute has no effect inside the defining crate.
- Derive liberally (`Debug`, `Clone`, `PartialEq`…) rather than implementing by hand.
- Traits for behaviour, structs for data; no trait hierarchies without a concrete need.

### Visibility and docs

- **`pub(crate)` by default.** Use `pub` only for what the binary or the integration tests in `tests/` need.
- Every `pub` item gets a `///` doc comment; functions returning `Result` get an `# Errors` section, functions that can panic get `# Panics`. Module-level docs use `//!`.
- Private and `pub(crate)` items: comment only when the logic is genuinely non-obvious.

### Errors

- **No `unwrap()` or `expect()` outside tests and `main`/startup.** In `main` and startup, `expect()` is allowed with a meaningful message. A panic in a request path is a denial of service.
- **Domain errors are typed with `thiserror`** (e.g. `PollClosed`, `NotCsMember`, `VoteAfterDeadline`): each maps to a specific HTTP response and French message.
- **`anyhow` only at the edges** (`main`, startup, scripts) and in extension-point traits whose concrete error belongs to the implementor (`Storage`, `Mailer`).

### Safety and arithmetic

- No `unsafe` (enforced with `unsafe_code = "forbid"`). If that ever has to change, every `unsafe` block needs a `// SAFETY:` comment explaining why it's sound.
- **Checked arithmetic** (`checked_add`, `saturating_add`…) on values derived from external data, such as summing tantièmes or vote weights.
- Validate sizes before allocating from external input (uploads, form fields).

## Security

- Never hardcode secrets, tokens or passwords, not even in tests or as placeholders. Configuration comes from environment variables; `.env` files are local only and git-ignored.
- Never log secrets, tokens, email addresses or other personal data, at any level. Redact before logging.
- Tokens (login, invitation, vote, Syndic actions, sessions) are random, generated with a cryptographically secure generator, and stored **hashed** (SHA-256), never in clear.
- Validate and sanitize all input at the boundary (forms, query strings, uploaded files, environment). Reject invalid input explicitly with a clear error; never silently truncate or coerce it.
- Never build SQL, shell commands or file paths by string concatenation with user input: `sqlx` parameters, `Command` with argument lists, paths resolved and checked against an allowed base directory.
- Every link sent by email that performs an action opens a confirmation page and acts only on POST (mail scanners open links).
- Prefer the safer API when two options do the same job. Don't add security theatre: complexity that feels secure without reducing risk.
- If a change introduces a security risk, do it only if asked, and call the risk out explicitly.

## Dependencies

- Don't add a dependency for something the standard library handles adequately.
- When proposing one, flag it if it's unmaintained, has known vulnerabilities or pulls a large transitive graph. `cargo deny` runs in CI.
- `Cargo.lock` is committed; don't unpin versions for convenience.

## Database

- Access through `sqlx` with compile-time checked queries; migrations under `migrations/`. Queries are string literals (`format!` defeats the check). After changing one, run `just prepare` and commit `.sqlx/`.
- The database enforces invariants (CHECK, FK, UNIQUE, EXCLUDE, a few triggers); Rust implements workflows and permissions. Don't duplicate a database invariant in Rust unless it's needed for a user-facing error message.
- Migrations must stay compatible with the previous release (expand, then contract in a later release), so rolling back the app image stays safe.
- Background jobs live in a PostgreSQL `jobs` table, processed by a tokio worker inside the same binary (`SELECT … FOR UPDATE SKIP LOCKED`, retries with exponential backoff, `dead` after max attempts). No external queue or job library.
- Jobs are inserted in the same transaction as the change that causes them.
- Time-based work (poll deadlines, reminders, daily digest) is not scheduled as future jobs: a sweeper runs every minute, asks the database what is due, and enqueues jobs with a `dedup_key` so a replay never sends an email twice.
- A community can be paused (`communities.suspended_at`, 0051): every sweeper rule that acts on a community filters `community_id in (select id from communities where suspended_at is null)`; the job runner drops its emails (`Job::paused_with_community`, login links excepted); `refuse_changes_when_paused` refuses its writes. A new rule, job kind or write route must keep to this.

## Web pages and emails

- **Pages work without JavaScript**; htmx and `static/js/forms.js` only enhance them.
- **No external resources and no inline code:** no third-party fonts, images, scripts or trackers, and no inline `<script>` or `<style>`, which the Content Security Policy blocks. Emails carry no remote images, tracking pixels or rewritten links.
- **Askama:** variables are escaped (`'` becomes `&#39;`), literal template text is not; templates cannot hold closures, so put that logic in a method of the page struct.
- **Visual direction:** colours are CSS custom properties with a light and a dark value; whatever is clickable has 10 px corners, only read-only status badges are pill-shaped. Check every change on a phone and on a computer, in light and dark.
- **Sensitive changes** (ending mandates, recording an AG, deleting, acting for others): the page reads by default, a button names the intent, and a confirmation page shows the exact effect before anything is written (see `/cs`).
- **Never state what isn't true yet:** text that depends on the instance (association registered, source code published, backups running) is shown according to the settings or the data, not hardcoded.

## Configuration and operations

- A new environment variable goes in `src/config.rs` (validated; an empty value counts as unset), in both `compose.yaml` and `compose.prod.yaml` (their variable lists are explicit), in `.env.example` and in `ops/server.env.example`.
- Deployment and provisioning are documented in `ops/provisioning.md`; run `just lint-ops` after touching `ops/` or a compose file.

## Tests

### Principles

- Tests document intent, not implementation: a refactor that keeps behaviour must not break them.
- Test names are sentences describing behaviour under a condition, e.g. `vote_after_deadline_is_rejected`, not `test_vote_3`.
- One logical assertion per test where practical; several `assert`s are fine when they verify the same behaviour.
- Don't test private internals directly; if you need to, the logic probably belongs behind a testable boundary.
- Prefer real dependencies to mocks. Mock only true external boundaries (network, clock), and mock the interface, not the implementation.

### When to write tests

- New behaviour: always, even a minimal test.
- Bug fixes: first a failing test that reproduces the bug, then the fix.
- Pure refactors: existing tests should suffice; if they don't, coverage was too thin.
- Don't chase a coverage number.

### How

- Unit tests in a `#[cfg(test)]` module at the bottom of the file they test; integration tests in `tests/`.
- `#[sqlx::test]` for anything touching the database: real PostgreSQL, fresh database per test. This also exercises our constraints and triggers.
- Fakes, not mock frameworks: `FakeMailer` records sent emails; storage tests run against a temporary directory. Design with traits so real test implementations can be injected.
- Traits with behavioural invariants (`Storage`, `Mailer`) have a shared `trait_contract` function, gated with `#[cfg(test)]` in the trait's module, that every implementation must pass.
- Prefer returning `Result` and asserting on the `Err` variant over `#[should_panic]`.
- `assert_eq!` / `assert_ne!` over bare `assert!`. Never compare floats with `==` (we shouldn't need floats: weights are integers).
- `proptest` where the input space is large: subdomain normalization, vote outcome calculation.
- When a proptest property fails, proptest saves the failing case under `proptest-regressions/`: commit those files, so the case is replayed on every run.
- A test that sets process-wide state (such as `app::set_source_code_url`) lives in a `tests/*.rs` file of its own.
- Check user-facing changes in a real browser, against a throwaway database, never against data you care about.

## Verification before calling a task done

1. `cargo fmt --check`
2. `cargo clippy --all-targets -- -D warnings`
3. `cargo test`
4. `cargo sqlx prepare --check -- --all-targets` (after `just prepare` if a query changed)
5. `cargo doc --no-deps` (catches broken intra-doc links)
6. `just lint-ops` when `ops/` or a compose file changed

## Git

- **Conventional Commits**: `<type>(<scope>): <description>`, imperative mood, lowercase, no trailing period, subject under 72 characters. Body (optional) explains *why*, wrapped at 72.
- Types: `feat` (user-visible behaviour), `fix` (bug), `refactor` (production code, behaviour unchanged), `perf`, `test`, `docs`, `chore` (tooling, config, dependencies), `ci`. Breaking changes: `BREAKING CHANGE:` footer.
- Write types carefully: release-please derives versions and the changelog from them; with squash merges, the PR title's type decides the bump (`feat` → minor, `fix` → patch).
- Sign off each commit (`git commit -s`): the Developer Certificate of Origin, see `CONTRIBUTING.md`.
- Work on short-lived branches; never commit directly to `main`. PRs are squash-merged and the PR title becomes the commit message.
- Never force-push a shared branch.
- Don't mix unrelated changes in one commit or PR; split them.
- Never commit `.env` files, credentials or real personal data.

## Planning

- For non-trivial features, write acceptance criteria and an explicit **out of scope** list before coding.
- Verify before asserting: if a note or issue mentions an API, a file or a behaviour, check it against the actual source or docs first.
- When unsure whether something belongs in the current change, ask rather than decide.
- Deferred work is recorded with *what*, *why* and *the plan* when it's picked up.
