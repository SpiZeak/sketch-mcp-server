# Changelog

# 2.0.2 (2026-12-15)


### Bug Fixes

* Page files and page references ending in `.JSON` (any case) are now recognised in unpacked Sketch folders and archives.


### Build

* The crate moved to the repository root; install from Git with `cargo install --git https://github.com/SpiZeak/sketch-mcp-server`.
* Requires Rust 1.89 or newer (`rust-version`). CI checks it, along with cargo-deny advisories, licenses and sources.


# 2.0.1 (2026-12-15)


### Build

* macOS release binaries are cross-compiled on Linux with cargo-zigbuild, because hosted macOS runners were unavailable. 2.0.0 was tagged but never published; this is the first 2.0 release.


# 2.0.0 (2026-12-15)


### BREAKING CHANGES

* The server is rewritten in Rust and ships as native binaries on GitHub Releases. The `sketch-mcp-server` npm package and the TypeScript server are removed.
* The REST, upload and SSE endpoints and the browser test page of `npm start` are removed. `--http` serves the standard MCP Streamable HTTP transport instead.
* `renderNodeAsBase64` returns an MCP image block, PNG by default.


### Bug Fixes

* `listNodes` filters, pagination `total`, `getDocumentStructure` truncation counts, `maxDepth: 0` and `groupSimilar`, substring `findNodesByName`, zero opacity and border thickness, corner radii and page order. See "Migrating from 1.x" in the README.
* Sketch archives are read in memory instead of being extracted to `/tmp` and left there.


# [1.2.0](https://github.com/mater1996/sketch-mcp-server/compare/v1.1.0...v1.2.0) (2025-09-04)


### Bug Fixes

* readme ([dfff7d9](https://github.com/mater1996/sketch-mcp-server/commit/dfff7d93bd079f9ebf8e6858c606195684b83f14))
* readme ([b7ec2cb](https://github.com/mater1996/sketch-mcp-server/commit/b7ec2cbd5e4b6916f9a19cfb8ff521caa8538e8d))


### Features

* add English documentation, simplify build process, and add MIT license ([be543d2](https://github.com/mater1996/sketch-mcp-server/commit/be543d2ad554e4a9cbf2ea660dafb38f9b452d6e))

# 1.1.0 (2025-09-04)


### Bug Fixes

* test ([9a7b0ba](https://example.com/commits/9a7b0bad8fc4d0680ec2e9ce3230d52fd05c3219))


### Features

* init ([027e80b](https://example.com/commits/027e80ba1f67ba9f0cd0bae910f846a2181b3c67))
