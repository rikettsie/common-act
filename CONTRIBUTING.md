# Contributing to Common Act

Thank you for your interest. Common Act helps the co-owners of a building and their conseil syndical decide together; it is maintained by volunteers. Everyone taking part follows the [code of conduct](CODE_OF_CONDUCT.md).

## Before you start

- For anything beyond a small fix, open an issue first, so we can agree on the approach.
- The interface and the emails are in French (support for other languages in the future); code, identifiers, commit messages and the documentation in this repository are in English.
- **Never commit real data:** no real building, person, address, lot or tantièmes, not even in tests. Test data is fictional (`@example.test`, « Résidence Démo »).
- Never commit secrets: `.env` files stay local.

## Development

The README explains how to run the app locally (`just up`) and the checks to run. Before opening a pull request, all of these must pass:

```sh
cargo fmt
just prepare        # after changing a SQL query: refreshes .sqlx/
cargo clippy --all-targets -- -D warnings
cargo test
cargo sqlx prepare --check -- --all-targets
cargo doc --no-deps
just lint-ops       # when you touch ops/ or the compose files
```

New behaviour comes with tests; a bug fix comes with a test that fails without it.

## Commits and pull requests

- Commit messages follow [Conventional Commits](https://www.conventionalcommits.org/): `feat:`, `fix:`, `docs:`, `refactor:`, `test:`, `chore:`, `ci:`… in the imperative mood, lowercase. Releases are built from them.
- Keep pull requests small and focused on one change.

## Developer Certificate of Origin

By contributing, you certify that you wrote the contribution or have the right to submit it under the project's licence, as stated in the [Developer Certificate of Origin](https://developercertificate.org/). Sign off each commit:

```sh
git commit -s
```

which adds a line `Signed-off-by: Your Name <your@email>` to the message. You may use your GitHub `noreply` address.

## Licence

Contributions are accepted under the project's licence, the [AGPL-3.0-or-later](LICENSE).
