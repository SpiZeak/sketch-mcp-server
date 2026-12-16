# Changelog

# 2.2.0 (2026-12-16)


### Features

* `getNodeInfo` and `getMultipleNodeInfo` accept compound IDs `<instanceId>/<layerId>` (and chains through nested instances) to show a layer as a specific instance does, with overrides, effective style, computed size and visibility.
* Expanded instances in structures and CSS now apply shared layer/text style overrides, per-colour overrides, text alignment and vertical sizing, and recompute child geometry for stacks, pins (Sketch 2025 `horizontalPins`/`verticalPins`), relative sizing (`percentageSize`) and resizing constraints.
* `getNodeInfo` reports Sketch 2025 pins, relative percentages, explicit constraints, vertical text alignment, blend modes, line markers and miter limits, image colour controls, and prototype overlay, presentation and scrolling fields.
* `getNodeCss` emits pins as the matching edge declarations, vertical text alignment as flex alignment, blend modes, line markers/notes, colour-control filters, background/motion blur notes and conic gradients.
* `exportAssets` renders JPG and WebP export presets, honours `shouldTrim` (cropping to visible content), `includedLayerIds` (export only selected layers), absolute preset sizes (`absoluteSize` with `visibleScaleType`) and names `.jpg` files. PDF, TIFF and EPS presets are skipped with a clear reason.
* Rendering: inner shadows use an inverted-alpha SVG filter; angular gradients are drawn as a clipped fan of wedges; text on a path uses SVG `textPath`; combined shapes with subtract, intersection, difference or rotated parts are drawn through nested masks; background blur blurs a clipped copy of the layers underneath; motion blur uses per-axis standard deviations from its angle.


### Bug Fixes

* Slice layers render their parent's content inside the slice frame with the slice's background, instead of producing empty images.
* Mask layers (both outline and alpha masks) are no longer painted as ordinary content in the output.
* Renders no longer draw image colour controls as ignored filters or warn that inner shadows and text paths are unsupported; the remaining approximation notes are reported in `warnings`.


### Documentation

* README describes the new node info fields, compound instance IDs, export formats and options, and the updated rendering approximations and supported effects.


# 2.1.6 (2026-12-16)


### Bug Fixes

* Frames clip their content as in Sketch: with Clip Content at its default (`clippingBehavior` 0, or none), images larger than their frame are cropped instead of spilling over neighbouring layers. Only Clip Content turned off (`clippingBehavior` 2) leaves content unclipped. `getNodeInfo` reports `clipsContent` for every frame, and `getNodeCss` gives frames that clip `overflow: hidden`.


# 2.1.5 (2026-12-16)


### Build

* The test fixture is in English and no longer embeds a Chinese font or Sketch's preview image, which shrinks it from 75 MB to 3.5 MB. Tests write CJK text as code points, and CI fails if CJK characters are added to the repository. The server itself is unchanged.


# 2.1.4 (2026-12-16)


### Bug Fixes

* Renders list inner shadows and text set on a path among their `warnings`. Neither is rendered (text on a path is drawn as ordinary text), but both used to be dropped without a word.


### Documentation

* The README explains why to use the server rather than letting an AI read a file directly, adds example prompts and a troubleshooting section, adds the server to Claude Code at user scope (`-s user`), and lists every rendering limitation. `--help` lists `SKETCH_MCP_FONT_DIRS`.


### Build

* Release notes start with a table of which file is for which computer, with setup steps for macOS, Linux and Windows.


# 2.1.3 (2026-12-16)


### Bug Fixes

* SVG renders of artboards, frames and symbol masters without a background colour are transparent, as in Sketch's own export, instead of drawing a white background. PNGs still get an opaque white base.
* Variable fonts get their real family and weight. A named instance's PostScript name such as `OpenSansRoman-Bold` is resolved through the font's `fvar` table (family "Open Sans", weight 700) instead of being guessed as "Open Sans Roman", so renders use the font, and a weight set on the `wght` axis (Sketch's Medium in a variable font) is no longer dropped.
* Text info and design-token JSON report `fontWeight`, and the CSS from `getNodeCss` and `getDesignTokens` resolves fonts the same way the renderer does.


# 2.1.2 (2026-12-15)


### Bug Fixes

* Layers laid out again inside instances stay within their maximum size, as well as their minimum, also when they fit their content.


### Build

* CI type-checks the macOS targets on Linux instead of waiting for a hosted macOS runner, which often never came and failed the run. The macOS tests run when CI is started by hand.


# 2.1.1 (2026-12-15)


### Performance Improvements

* PNG renders resample images drawn well below their own size to the pixels they cover, once per render. A product listing page that repeats large photos as thumbnails renders about 3.5× faster, and the thumbnails no longer alias.


# 2.1.0 (2026-12-15)


### Features

* Sketch 2025 and newer documents are supported: frames, graphics, sections and variant sets, stack layout, sizing, clipping, per-side borders, tints, colour variables and shared styles.
* `getNodeInfo` reports a layer's kind, stack layout, sizing, minimum and maximum size, clipping, shared style, variant values, tint fills, border sides and the colour variable behind each colour. `listNodes` accepts kinds such as `frame` as its `type`, and `getNodesSummary` counts them.
* Symbol tools report variant sets and property values. Library variant sets (`foreignVariantSets`) are loaded, so library buttons and icons no longer render as placeholders.
* New tools: `getDesignTokens` (colour variables and shared text and layer styles, as JSON or CSS), `getNodeCss` (a layer and its descendants as CSS, stacks as flexbox) and `getComponentSpec` (a variant set's properties, shared CSS and per-variant differences).
* Rendering: frames paint their fills, borders and corner radii (smooth corners approximated); tints recolour their contents; stacks inside instances are laid out again for the instance's size and overrides, wrapping stacks included; visibility, tint, text colour and alignment, and fill and border colour overrides apply; shape groups scale with their layer.
* Text is measured by shaping it with HarfRust, so wrapping and layout account for kerning.
* Fonts embedded in a document's library files are used when those files sit next to it, and `SKETCH_MCP_FONT_DIRS` adds font folders.


### Bug Fixes

* A value of the wrong type no longer makes a document fail to load: it falls back to its default, an unreadable entry is dropped and an unreadable page is skipped.
* Sketch 2025 text wraps according to its sizing; layer blurs in the `blurs` list are read.


### Performance Improvements

* Text measurement caches face matching and widths, and wraps without re-measuring whole lines; override lookups are indexed.


### Build

* `rmcp` 3.15.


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

* `listNodes` filters, pagination `total`, `getDocumentStructure` truncation counts, `maxDepth: 0` and `groupSimilar`, substring `findNodesByName`, zero opacity and border thickness, corner radii and page order.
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
