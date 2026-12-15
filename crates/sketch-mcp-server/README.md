# sketch-mcp-server (Rust)

An MCP server that loads Sketch design files and gives AI tools their structure, styles,
text and rendered images. This is a Rust port of the TypeScript server in the repository
root. It keeps the same 17 tool names, fixes that server's bugs, and renders real PNGs.

## Build

```bash
cargo build --release
# binary: target/release/sketch-mcp-server
```

## Use with an MCP client

stdio (the default):

```bash
claude mcp add sketch -- /path/to/sketch-mcp-server
```

```json
{
  "mcpServers": {
    "sketch": { "command": "/path/to/sketch-mcp-server" }
  }
}
```

Streamable HTTP:

```bash
sketch-mcp-server --http 127.0.0.1:3000   # endpoint: http://127.0.0.1:3000/mcp
```

Only `localhost`, `127.0.0.1` and `::1` Host headers are accepted, which blocks DNS
rebinding. Add `--allow-host NAME` to accept others. Each HTTP session has its own loaded
document. `loadSketchByPath` can read any file the server process can, so don't expose
the HTTP endpoint to untrusted networks.

| Environment variable | Meaning |
|---|---|
| `SKETCH_MCP_MAX_RESPONSE_BYTES` | Largest JSON tool result (default 262144, `0` = no limit). Larger results return an error explaining how to narrow the request. |
| `RUST_LOG` | Log filter for stderr, e.g. `sketch_mcp_server=debug`. |

## Tools

| Tool | Purpose |
|---|---|
| `loadSketchByPath` | Load a `.sketch` file, an unzipped Sketch folder, or a Sketch JSON file (`~` is expanded) |
| `loadSketchByConfig` | Load `{"document": {"pages": [...]}}` from the call itself |
| `listPages` | Pages with layer counts |
| `getNodesSummary` | Counts and samples grouped by type, style, position or size |
| `getDocumentStructure` | Hierarchy of every page, limited by depth and node budget; field filters, summary mode, grouping |
| `getPageStructure` | Hierarchy below one page or node |
| `listNodes` / `listNodesByPage` | Filter by type and name, paginated, with the true `total` |
| `findNodesByName` | Case-insensitive substring search (or `exact`), with each match's layer path |
| `getNodeInfo` / `getMultipleNodeInfo` | Full details: frame, opacity, fills (including gradients), borders, shadows, blur, text runs and fonts, corner radii, symbol data, children |
| `getNodePosition` | Position relative to the parent and on the page |
| `getSymbolMasters` / `getSymbolInstances` | Paginated; library symbols are included, and instances can be filtered by `symbolID` |
| `getSymbolMasterBySymbolID` | A master, local or from a library |
| `getSymbolInstanceStyles` | An instance's style, overrides and its master's style |
| `renderNodeAsBase64` | PNG image (default) or SVG of any artboard, group, symbol, layer, or a whole page |

## Rendering

PNGs are rendered with [resvg](https://github.com/linebender/resvg). The renderer handles:
- layer frames, rotation, flips and opacity
- Sketch bezier paths, per-corner radii and combined shapes
- solid, linear and radial fills, plus image fills
- inside, centre and outside borders, with dashes
- drop shadows and gaussian blur, and clipping masks
- embedded bitmaps
- styled text runs, with wrapping for fixed-width text, including CJK
- symbol instances, with text and nested-symbol overrides, instance `scale`, and resizing constraints

Fonts come from the system plus any fonts embedded in the document. When a font is
missing, a short list of likely fallbacks is searched instead of every installed font,
which matters on machines with thousands of fonts. A render's metadata lists any
approximations as `warnings`.

The renderer does not yet handle text on paths, angular gradients (drawn as linear),
background blur, inner shadows, or exact text metrics for wrapping.

## Behaviour changes from the TypeScript server

- **Protocol:** uses the official Rust MCP SDK (`rmcp`). Notifications no longer get replies, messages split across reads parse correctly, and tool failures return `isError` results instead of JSON-RPC errors.
- **Loading:** archives are read in memory, and only their JSON is decompressed. Nothing is extracted to `/tmp`. The TS server extracted every file, fonts included, and never deleted it. The TS server also hung forever while extracting on Node 26, the version tested.
- **Page order:** pages follow `document.json`, and `meta.json` is read.
- **`listNodes`:** the filters work. The TS server passed its arguments in the wrong order, so `type` was used as the limit. `nameContains` is now exposed.
- **`total`:** paginated tools report the number of matches, not the page size.
- **`getDocumentStructure`:** `maxNodesPerPage` limits the whole page, breadth-first. Truncated pages report real counts. `maxDepth: 0` is honoured, and `groupSimilar` works (it did nothing before). Nodes cut off by the depth limit report `childCount` instead of an empty `children`.
- **`findNodesByName`:** does the substring search its description always claimed.
- **Node info:** an explicit opacity or border thickness of 0 is kept (the TS server turned both into 1). Fill and border types are names (`"gradient"`, `"inside"`). Gradients are described. Rectangles use Sketch's per-corner radii instead of a stale `fixedRadius`. Text reports alignment, line height, letter spacing and per-run styles. Instances report their master.
- **Output size:** results are compact JSON, and whole numbers are written as integers. Oversized results produce an error instead of megabytes of JSON.
- **`renderNodeAsBase64`:** returns an MCP image block. PNG is the default and is capped at 1568 px on the long edge (`maxSize`); `scale` raises the pixel density.
- **Removed:** the bespoke REST, upload and SSE endpoints of `npm start`. `--http` replaces them with the standard Streamable HTTP transport.

## Performance

Measured on a document with 74 MB of JSON (26k layers):

| | Load | Peak memory |
|---|---|---|
| TypeScript on Bun | 255 ms | 405 MiB |
| TypeScript on Node | 427 ms | 465 MiB |
| **Rust** | **~190 ms** | **84 MiB after load** (222 MiB with a full 4 MB structure dump) |

Layer trees are decoded into typed structs. Bulky fields (`style`, `attributedString`,
`points`, overrides) stay as raw JSON until a tool needs them. A text-heavy 750×1624
artboard renders to PNG in about 60 ms.

## Development

```bash
cargo test                      # unit, fixture (test/test.sketch) and stdio end-to-end tests
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```
