# Contributing to `ga-library`

Thank you for your interest in contributing to `ga-library`.

## Engineering Invariants

- **Memory and panic safety:** Workspace lints forbid `unsafe_code` and deny `clippy::unwrap_used`, `clippy::expect_used`, `clippy::panic`, `clippy::todo`, and `clippy::unimplemented`. Return `Result<T, E>` instead of panicking.
- **Permissive licenses only:** New dependencies must use permissive OSI licenses (`MIT`, `Apache-2.0`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `Zlib`, `Unicode-3.0`, `CC0-1.0`). Copyleft dependencies are not accepted.
- **Offline tests:** Every parser, adapter, and retrieval change requires deterministic offline tests covering both valid and malformed inputs.
- **Focused pull requests:** Unverified bulk refactors, typo-farming changes, and unreviewed generated submissions will be closed without review.

## Local Verification

Run these commands locally before opening a pull request:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace -- --test-threads=1
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps
```

## Pull Request Rules

- Link an open issue or provide a minimal reproduction command.
- Disclose AI-assisted edits and confirm line-by-line human review.
- Use Conventional Commits (`feat(scope): summary`, `fix(scope): summary`, `docs(scope): summary`).
- Update `CHANGELOG.md` for user-visible changes.
