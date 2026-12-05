# Contributing

Thanks for your interest in tinyobserve. Open an issue before a large change, so we can agree on the need first.

## Pull requests we review

We review a pull request only when all of these hold. We ignore a pull request that misses any of them, without comment.

- **It has a description** with three sections:
  - `## Problem`: what is wrong or missing.
  - `## Behaviour`: what changes for a user or operator.
  - `## Validation`: what you ran to prove it.
- **Every commit is signed.** GitHub must show each commit as Verified. See [signing commits](https://docs.github.com/en/authentication/managing-commit-signature-verification/signing-commits).
- **CI passes** on the pull request's latest commit.

## Commits

Commit messages follow [Conventional Commits](https://www.conventionalcommits.org/): `type(scope): lowercase imperative summary`, with type `feat`, `fix`, `test`, `docs`, `refactor`, `ci` or `chore`. A change that operators must act on when they upgrade carries a `BREAKING CHANGE:` footer.

## Before you push

Run the checks that CI runs. The list is the Gate section of [CLAUDE.md](CLAUDE.md), and .github/workflows/ci.yml is the authority. The browser tests need only Docker: `scripts/e2e.sh up --build --exit-code-from playwright`, then `scripts/e2e.sh down --rmi local`.
