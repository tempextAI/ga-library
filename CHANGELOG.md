# Changelog

All notable changes to `ga-library` are documented in this file.
This project follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.8.0] - 2026-12-27

### Added

- Initial public `Apache-2.0` clean-room release of the headless `ga-library` workspace (`ga-library-core`, `ga-library-server`, and `ga-library` CLI/MCP).
- Self-contained TOML settings storage, dotted-key editor, 17 built-in theme palettes, and cross-OS declarative menu model with zero external private dependencies.
- Full 40-tool stdio MCP server (`ga-library mcp`) and loopback HTTP `/invoke`, OPDS 1.2, and `kosync` server (`ga-library-server`).
- 5-pillar hybrid RRF retrieval engine (BM25, custom vectors, knowledge graph, content-addressed storage, and structured page index).
- Google OKF v0.2 and Obsidian Vault import and export adapters, Reading Bags, and provenance-linked annotations.
