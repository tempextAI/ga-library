# ga-library

Offline-first Rust library catalog, Library of Congress Card Catalog notation, 5-pillar hybrid Reciprocal Rank Fusion (RRF) retrieval engine, Google OKF v0.2 and Obsidian Vault adapters, OPDS 1.2 acquisition feed, KOReader `kosync` state store, loopback HTTP API, and 40-tool stdio MCP server.

## License

Licensed under the [Apache License, Version 2.0](LICENSE). See [NOTICE](NOTICE) for copyright and attribution details.

## Workspace Crates

| Crate | Purpose |
| --- | --- |
| `ga-library-core` | Pure-Rust catalog store, bibliographic metadata and provenance extraction, Library of Congress 21-class catalog cards, OKF v0.2 and Obsidian adapters, Reading Bags, provenance annotations, OPDS 1.2 feed, `kosync`, and 5-pillar hybrid RRF retrieval engine (`#![forbid(unsafe_code)]`, zero panics). |
| `ga-library-server` | Loopback HTTP catalog server, OPDS 1.2 feed, `kosync` endpoints, `/v1/settings`, `/v1/themes`, `/v1/keybindings`, and `/invoke` (40 tools). |
| `ga-library` (`crates/cli`) | Machine-first CLI (`--json`) and newline-delimited JSON-RPC 2.0 stdio MCP server (`ga-library mcp`). |

## Install

### Homebrew (macOS)

```sh
brew tap tempextAI/tap https://github.com/tempextAI/homebrew-tap
brew install tempextAI/tap/ga-library
```

### Build from Source (Rust 1.100.1+)

```sh
cargo install --path crates/cli
```

## Quickstart

```sh
# Check health and inventory
ga-library --json health
ga-library --json doctor

# Register a document and sync a local folder
ga-library register ./book.epub --tag architecture --collection reading
ga-library sync --root ./library --save

# Run zero-config hybrid RRF retrieval
ga-library --json retrieve "distributed consensus" --mode auto --limit 5

# Inspect page outlines and open one cited page
ga-library --json pages <item-id>
ga-library --json page page://<doc>/p1

# Export Google OKF v0.2 or Obsidian Vault bundles
ga-library okf export --out ./okf-export
ga-library obsidian export --out ./obsidian-export

# Start the stdio MCP server (40 tools) or loopback HTTP server
ga-library mcp
ga-library-server --bind 127.0.0.1:47820
```

## Verification

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace -- --test-threads=1
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps
```

## Security and Contributing

- See [SECURITY.md](SECURITY.md) for private vulnerability reporting.
- See [CONTRIBUTING.md](CONTRIBUTING.md) before opening a pull request.
