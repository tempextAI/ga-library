## Summary

Describe what changed and why in plain, concrete English.

## Linked Issue

Closes #

## AI Assistance Disclosure

- [ ] No AI tools used, OR AI-assisted changes were reviewed line by line and verified locally by the author.

## Verification Evidence

- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] `cargo test --workspace -- --test-threads=1`
- [ ] `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps`
- [ ] No `unsafe` code (`#![forbid(unsafe_code)]`) and no `.unwrap()` / `.expect()` / `panic!()`
- [ ] `CHANGELOG.md` updated for user-visible changes
