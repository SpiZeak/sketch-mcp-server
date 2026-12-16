# Sketch MCP Server

An MCP server that loads Sketch design files and gives AI tools their structure, styles,
text and rendered images, for design-to-code workflows.

Version 2 is a Rust rewrite of the original TypeScript server. It keeps the original 17 tool
names, adds design-token, CSS and component-spec tools, fixes that server's bugs, and renders real PNGs. It reads both
older files and those of Sketch 2025 and newer (frames, graphics, stacks, variants, colour
variables); see [Sketch 2025 and newer](#sketch-2025-and-newer). See
[Migrating from 1.x](#migrating-from-1x) for what changed. The 1.x npm package is no longer
maintained.

## Why not let the AI read the file?

A `.sketch` file is a zip archive of JSON. Read directly, an AI has to unpack it and interpret
the format itself: colours are floats between 0 and 1, styles and symbols are internal IDs,
stacks and sizing follow Sketch's own rules, and there is no picture of the design beyond the
small preview Sketch saves. Large documents do not fit at all: one with 26,000 layers holds
74 MB of JSON. With this server the AI asks for what it needs instead: a summary, one
screen's structure, CSS, design tokens, component specs, and rendered images to compare its
work against.

## Install

### Prebuilt binary

Each [release](https://github.com/SpiZeak/sketch-mcp-server/releases) has a single
self-contained binary per platform, with a `.sha256` file next to it:

| Platform | Asset |
|---|---|
| macOS, Apple silicon | `sketch-mcp-server-aarch64-apple-darwin` |
| macOS, Intel | `sketch-mcp-server-x86_64-apple-darwin` |
| Linux x86_64 (static) | `sketch-mcp-server-x86_64-unknown-linux-musl` |
| Linux arm64 (static) | `sketch-mcp-server-aarch64-unknown-linux-musl` |
| Windows x86_64 | `sketch-mcp-server-x86_64-pc-windows-msvc.exe` |

```bash
mkdir -p ~/.local/bin
curl -fL -o ~/.local/bin/sketch-mcp-server \
  https://github.com/SpiZeak/sketch-mcp-server/releases/latest/download/sketch-mcp-server-aarch64-apple-darwin
chmod +x ~/.local/bin/sketch-mcp-server
```

Replace the asset name with your platform's from the table. `~/.local/bin` is on `PATH` on
many Linux distributions but not on macOS by default: add it (for example
`export PATH="$HOME/.local/bin:$PATH"` in `~/.zshrc`) or give MCP clients the full path.

The macOS binaries are not notarized. Downloading with `curl` avoids Gatekeeper's
quarantine; if you download through a browser, run
`xattr -d com.apple.quarantine sketch-mcp-server` once.

### From source

Requires Rust 1.89 or newer.

```bash
cargo install --git https://github.com/SpiZeak/sketch-mcp-server
# or, from a checkout:
cargo install --path .
```

This puts `sketch-mcp-server` in `~/.cargo/bin`.

## Use with an MCP client

stdio (the default):

```bash
claude mcp add -s user sketch -- sketch-mcp-server
```

`-s user` makes the server available in all your projects. Without `-s` it is added to the
current project only; `-s project` writes it to the repository's `.mcp.json`, so everyone
working in that repository gets it (each person still needs the binary).

```json
{
  "mcpServers": {
    "sketch-mcp-server": { "command": "sketch-mcp-server" }
  }
}
```

Use the binary's full path if it is not on the client's `PATH`.

### Without installing (macOS and Linux)

MCP clients start a local command, so a config cannot point at a download URL directly.
This config downloads the release binary for your platform on first start, caches it in
`~/.cache/sketch-mcp-server/<version>/`, and runs the cached copy afterwards. Change
`v=` to move to another release.

```json
{
  "mcpServers": {
    "sketch-mcp-server": {
      "command": "sh",
      "args": [
        "-c",
        "v=v2.1.3; b=${XDG_CACHE_HOME:-$HOME/.cache}/sketch-mcp-server/$v/sketch-mcp-server; [ -x $b ] || { t=$(uname -m | sed s/arm64/aarch64/)-$(uname -s | sed -e s/Darwin/apple-darwin/ -e s/Linux/unknown-linux-musl/); mkdir -p ${b%/*} && curl -fsSL -o $b.part https://github.com/SpiZeak/sketch-mcp-server/releases/download/$v/sketch-mcp-server-$t && chmod +x $b.part && mv $b.part $b; } && exec $b"
      ]
    }
  }
}
```

The script assumes the cache path has no spaces.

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
| `SKETCH_MCP_FONT_DIRS` | Extra font folders for rendering, separated like `PATH`. Fonts embedded in the document are always used, and so are fonts embedded in its libraries' `.sketch` files when they sit next to it under the library's name (e.g. `Design System.sketch`). |

`sketch-mcp-server --help` lists these options and variables; `--version` prints the version.

## Example prompts

Once the server is added, ask in plain language and the AI picks the tools:

- "Load ~/Design/app.sketch and list its pages and main screens."
- "Build the Checkout frame in React with CSS modules, using the design tokens as CSS variables."
- "Write a spec for the Button component's variants."
- "Render the Checkout frame and compare it with the page you built."

## Tools

| Tool | Purpose |
|---|---|
| `loadSketchByPath` | Load a `.sketch` file, an unzipped Sketch folder, or a Sketch JSON file (`~` is expanded) |
| `loadSketchByConfig` | Load `{"document": {"pages": [...]}}` from the call itself |
| `listPages` | Pages with layer counts |
| `getNodesSummary` | Counts and samples grouped by type, style, position or size |
| `getDocumentStructure` | Hierarchy of every page, limited by depth and node budget; field filters, summary mode, grouping |
| `getPageStructure` | Hierarchy below one page or node |
| `listNodes` / `listNodesByPage` | Filter by type (a Sketch class, or a kind such as `frame` or `graphic`) and name, paginated, with the true `total` |
| `findNodesByName` | Case-insensitive substring search (or `exact`), with each match's layer path |
| `getNodeInfo` / `getMultipleNodeInfo` | Full details: frame, opacity, fills (including gradients), borders, shadows, blur, text runs and fonts, corner radii, symbol data, children; kind, stack layout, sizing, shared style, variant and colour variable names |
| `getNodePosition` | Position relative to the parent and on the page |
| `getSymbolMasters` / `getSymbolInstances` | Paginated; library symbols are included with their variant properties, and instances can be filtered by `symbolID` |
| `getSymbolMasterBySymbolID` | A master, local or from a library |
| `getSymbolInstanceStyles` | An instance's style, overrides and its master's style |
| `getDesignTokens` | Colour variables and shared text and layer styles of the document and its libraries, filtered by type and name; as JSON, or as CSS custom properties and classes (`format: "css"`) |
| `getNodeCss` | CSS for a node and its descendants: stacks as flexbox, sizing, fills, borders, radii, shadows, text, colour variables as `var(--name)` |
| `getComponentSpec` | A variant set's properties and values, the CSS all variants share, and per variant only what differs |
| `renderNodeAsBase64` | PNG image (default) or SVG of any frame, artboard, group, symbol, layer, or a whole page |

The server also sends MCP clients a short recommended workflow in its `instructions`.

## Keeping responses small

Start broad and narrow down, rather than dumping the whole document:

1. **Overview:** `getNodesSummary` gives counts and a few samples per group.
2. **Structure:** `getDocumentStructure` with `fields`, `maxDepth` or `summaryMode`.
3. **Details:** `getMultipleNodeInfo` for the nodes you need.
4. **Visual check:** `renderNodeAsBase64` on key artboards or components.

```jsonc
// 1. Load the file
{ "name": "loadSketchByPath", "arguments": { "path": "/path/to/design.sketch" } }

// 2. Summary grouped by type
{ "name": "getNodesSummary", "arguments": { "groupBy": "type", "includeStats": true, "maxSamples": 5 } }

// 3. Filtered hierarchy
{ "name": "getDocumentStructure", "arguments": { "fields": ["id", "name", "type", "children"], "maxDepth": 3 } }

// 4. Details for chosen nodes
{ "name": "getMultipleNodeInfo", "arguments": { "nodeIds": ["<node id>", "<node id>"] } }

// 5. Render a node as PNG
{ "name": "renderNodeAsBase64", "arguments": { "nodeId": "<node id>" } }
```

| Use case | Tool |
|---|---|
| Overall structure | `getNodesSummary` |
| Page hierarchy | `getDocumentStructure` with `fields` / `maxDepth` |
| Finding specific nodes | `findNodesByName`, `listNodes` with `type` / `nameContains` |
| Full node details | `getMultipleNodeInfo` |
| Components | `getSymbolMasters`, `getSymbolInstanceStyles` |
| Colours and type styles | `getDesignTokens` (`format: "css"` for a stylesheet) |
| Implementing a screen | `getNodeCss` on the frame, `getComponentSpec` for each component it uses |
| Visual confirmation | `renderNodeAsBase64` |

## Troubleshooting

- **The server does not connect.** Run `claude mcp get sketch` (or `/mcp` in Claude Code) to
  see its status and command. Usually the command does not exist: use the binary's full path,
  and check that it runs with `sketch-mcp-server --version`.
- **Text renders in the wrong font.** The font is not installed. Install it, or point
  `SKETCH_MCP_FONT_DIRS` at a folder that has it.
- **A result is "over the response limit".** Narrow the request with `fields`, `maxDepth`,
  `summaryMode` or a `pageId`, page through lists with `limit` and `offset`, or raise
  `SKETCH_MCP_MAX_RESPONSE_BYTES`.
- **macOS refuses to run the binary.** Run `xattr -d com.apple.quarantine sketch-mcp-server`
  once.

## Rendering

PNGs are rendered with [resvg](https://github.com/linebender/resvg). The renderer handles:
- layer frames, rotation, flips and opacity
- Sketch bezier paths, per-corner radii and combined shapes (intersections and rotated parts
  are approximated)
- solid, linear and radial fills, plus image fills
- inside, centre and outside borders, with dashes
- drop shadows and gaussian blur, and clipping masks
- embedded bitmaps in PNG, JPEG, GIF or WebP
- styled text runs, with wrapping for fixed-width text, including CJK
- symbol instances, with text and nested-symbol overrides, instance `scale`, and resizing constraints
- Sketch 2025+ frames (fills, borders, corner radii, smooth corners, per-side borders, clipping), tints on graphics and instances, and stack layout inside instances (wrapping stacks included), laid out again for their size and overrides
- overrides of visibility, tint, text colour and alignment, and fill and border colours

SVG renders of artboards, frames and symbol masters without a background colour are
transparent, as in Sketch's own export. PNGs always get an opaque white base.

Fonts come from the system, `SKETCH_MCP_FONT_DIRS`, fonts embedded in the document, and fonts
embedded in the `.sketch` files of its libraries when they sit next to it. Variable fonts get
their real family and weight from the font's named instances and weight axis. When a font is
missing, a short list of likely fallbacks is searched instead of every installed font,
which matters on machines with thousands of fonts.

Text is measured by shaping it (with [HarfRust](https://github.com/harfbuzz/harfrust)), so
wrapping and stack layout account for kerning and ligatures. For PNG output, images drawn well
below their own size are resampled once per render to the pixels they cover, so pages that
repeat large photos as thumbnails render several times faster and without aliasing.

The renderer does not yet handle text on paths (drawn as ordinary text), angular gradients
(drawn as linear), background and motion blur, inner shadows, or images in other formats. A
render's metadata lists each of these, and the approximated shapes above, as `warnings`.

## Sketch 2025 and newer

Sketch 2025 replaced artboards with frames and added graphics, stacks, variants and per-side
borders. Its files have no `artboard` layers: screens are `group`s with frame behaviour.
The tools report this as follows:

- **Kinds:** groups and symbol masters carry a `kind`: `frame`, `graphic`, `group`,
  `variantSet` or `section`. `listNodes` accepts a kind as its `type` (`"type": "frame"`), and
  `getNodesSummary` counts frames, graphics, variant sets and sections apart from groups.
- **Layout:** `getNodeInfo` gives a stack's `layout` (`direction`, `gap`, `justify`, `align`,
  `padding`), a layer's `sizing` (`fixed`, `fit`, `fill` or `relative` per axis), `minSize`,
  `maxSize`, `layoutItem` and `clipsContent`.
- **Design tokens:** colours name their colour variable (`"swatch": "Brand/Primary"`), layers
  name their shared layer or text style (`sharedStyle`), and `getDesignTokens` lists every
  swatch and shared style with its values, including those from libraries.
- **Variants:** masters and instances report their variant set and property values, e.g.
  `{"set": "Button", "properties": {"Type": "Primary", "Size": "Medium"}}`.
- **Tints:** fills that are tints are marked `"tint": true`.
- **Per-side borders:** borders report `sides` with a thickness per side. Sketch has not
  published this part of the file format; the values are read the way Sketch's plugin API
  (2026.1) describes a border's `sides`: a thickness per side, where 0 turns a side off.

## Migrating from 1.x

- **Install:** the server is a native binary instead of the `sketch-mcp-server` npm package. Replace `"command": "npx", "args": ["sketch-mcp-server"]` with the binary.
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
- **Removed:** the bespoke REST, upload and SSE endpoints and the test page of `npm start`. `--http` replaces them with the standard Streamable HTTP transport.

## Performance

Measured with version 2.0.0 on a document with 74 MB of JSON (26k layers):

| | Load | Peak memory |
|---|---|---|
| TypeScript 1.x on Bun | 255 ms | 405 MiB |
| TypeScript 1.x on Node | 427 ms | 465 MiB |
| **Rust** | **~190 ms** | **84 MiB** |

Layer trees are decoded into typed structs. Bulky fields (`style`, `attributedString`,
`points`, overrides) stay as raw JSON until a tool needs them. Decoding is lenient: a value of
the wrong type falls back to its default, an entry that cannot be read is dropped, and an
unreadable page is skipped, so one odd value written by a plugin or script cannot make a file
unreadable. `tests/robustness.rs` checks this on mutated documents (`SKETCH_FUZZ_CASES` runs
more cases). A text-heavy 750×1624
artboard renders to PNG in about 60 ms.

## Development

```bash
cargo test                      # unit, fixture (tests/fixtures/test.sketch) and stdio end-to-end tests
cargo clippy --all-targets -- -D warnings
cargo fmt --check
cargo deny check                # advisories, licenses, sources (needs cargo-deny)
cargo run -- --http 127.0.0.1:3000
```

### Releasing

1. Set `version` in `Cargo.toml`, set `v=` in the
   [config without installing](#without-installing-macos-and-linux) to the new tag, and add
   the entry to `CHANGELOG.md`.
2. Commit, then tag and push: `git tag vX.Y.Z && git push origin vX.Y.Z`.

The [release workflow](.github/workflows/release.yml) checks that the tag matches the
crate version, runs clippy and the tests, builds the five binaries, and publishes the
GitHub release. Its notes start with a table of which file is for which computer, with
setup steps, above GitHub's generated list of changes. When you add or remove a target,
update that table in the workflow as well as the one under [Install](#prebuilt-binary).

## License

MIT. See [LICENSE](./LICENSE).

## Support

Report problems or questions in the [issue tracker](https://github.com/SpiZeak/sketch-mcp-server/issues).
