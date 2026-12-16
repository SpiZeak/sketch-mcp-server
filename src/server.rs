//! The MCP server: tool definitions and the loaded-document state.

use std::path::PathBuf;
use std::sync::{Arc, PoisonError, RwLock};

use base64::Engine;
use rmcp::handler::server::{router::tool::ToolRouter, wrapper::Parameters};
use rmcp::model::{CallToolResult, ContentBlock};
use rmcp::{ServerHandler, schemars, tool, tool_handler, tool_router};
use serde::de::Error as _;
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};

use crate::analysis::{self, DocumentStructureOptions, GroupBy, StructureOptions, TokenKind};
use crate::render::{self, Format, RenderOptions};
use crate::sketch::document::Document;
use crate::sketch::loader;

/// Default cap on a JSON tool result. A whole large document dumped as JSON is useless to a
/// model and can crash clients; callers get an error telling them how to narrow the request.
pub(crate) const DEFAULT_MAX_RESPONSE_BYTES: usize = 256 * 1024;

type ToolResult = Result<CallToolResult, String>;

#[derive(Clone)]
pub struct SketchServer {
    document: Arc<RwLock<Option<Arc<Document>>>>,
    max_response_bytes: usize,
    /// Whether exportAssets may write files. Off over HTTP, where the caller is not
    /// necessarily on the machine the files would be written to.
    file_writes: bool,
    tool_router: ToolRouter<Self>,
}

impl Default for SketchServer {
    fn default() -> Self {
        Self::new()
    }
}

/// Accepts integers, integral floats (`10.0`) and numeric strings, which models often send.
fn lenient_usize<'de, D: Deserializer<'de>>(de: D) -> Result<Option<usize>, D::Error> {
    match Option::<Value>::deserialize(de)? {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(num)) => num
            .as_u64()
            .or_else(|| num.as_f64().filter(|f| *f >= 0.0 && f.fract() == 0.0).map(|f| f as u64))
            .map(|v| Some(v as usize))
            .ok_or_else(|| D::Error::custom("expected a non-negative integer")),
        Some(Value::String(s)) => s
            .trim()
            .parse()
            .map(Some)
            .map_err(|_| D::Error::custom("expected a non-negative integer")),
        Some(_) => Err(D::Error::custom("expected a non-negative integer")),
    }
}

fn lenient_f64_required<'de, D: Deserializer<'de>>(de: D) -> Result<f64, D::Error> {
    lenient_f64(de)?.ok_or_else(|| D::Error::custom("expected a number"))
}

fn lenient_f64<'de, D: Deserializer<'de>>(de: D) -> Result<Option<f64>, D::Error> {
    match Option::<Value>::deserialize(de)? {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(num)) => Ok(num.as_f64()),
        Some(Value::String(s)) => s
            .trim()
            .parse()
            .map(Some)
            .map_err(|_| D::Error::custom("expected a number")),
        Some(_) => Err(D::Error::custom("expected a number")),
    }
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NodeIdParams {
    /// The ID of the node (its `do_objectID`).
    pub node_id: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LoadPathParams {
    /// Path to a .sketch file, an unzipped Sketch directory, or a Sketch JSON file. `~` is expanded.
    pub path: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct LoadConfigParams {
    /// A Sketch config object: {"document": {"name": "...", "pages": [<page layer>, ...]}}.
    pub cfg: Value,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FindByNameParams {
    /// Text to search for in layer names (case-insensitive substring match).
    pub name: String,
    /// Maximum number of results to return (default 10).
    #[serde(default, deserialize_with = "lenient_usize")]
    pub limit: Option<usize>,
    /// Require the whole name to match exactly, case-sensitively (default false).
    #[serde(default)]
    pub exact: Option<bool>,
    /// Number of matches to skip (default 0), to page through more than `limit`.
    #[serde(default, deserialize_with = "lenient_usize")]
    pub offset: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FindByTextParams {
    /// Text to search for in the text layers' content (case-insensitive substring match).
    pub text: String,
    /// Only search below this page or node (default: every page).
    #[serde(default)]
    pub page_id: Option<String>,
    /// Maximum number of results to return (default 20).
    #[serde(default, deserialize_with = "lenient_usize")]
    pub limit: Option<usize>,
    /// Number of matches to skip (default 0).
    #[serde(default, deserialize_with = "lenient_usize")]
    pub offset: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ListNodesParams {
    /// Only nodes of this type: a Sketch `_class` such as "text", "rectangle" or "symbolInstance", or a Sketch 2025+ container kind: "frame", "graphic", "variantSet" or "section".
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    /// Only nodes whose name contains this text (case-insensitive).
    #[serde(default)]
    pub name_contains: Option<String>,
    /// Maximum number of results to return (default 50).
    #[serde(default, deserialize_with = "lenient_usize")]
    pub limit: Option<usize>,
    /// Number of matching results to skip (default 0).
    #[serde(default, deserialize_with = "lenient_usize")]
    pub offset: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ListNodesByPageParams {
    /// The ID of the page (or of any container node) whose descendants to list.
    pub page_id: String,
    /// Only nodes of this type: a Sketch `_class` such as "text" or "rectangle", or a container kind such as "frame" or "graphic".
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    /// Only nodes whose name contains this text (case-insensitive).
    #[serde(default)]
    pub name_contains: Option<String>,
    /// Maximum number of results to return (default 50).
    #[serde(default, deserialize_with = "lenient_usize")]
    pub limit: Option<usize>,
    /// Number of matching results to skip (default 0).
    #[serde(default, deserialize_with = "lenient_usize")]
    pub offset: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MultipleNodeParams {
    /// Node IDs to look up (at most 100).
    pub node_ids: Vec<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PageStructureParams {
    /// The ID of the page (or of any node) whose hierarchy to return.
    pub page_id: String,
    /// Include position, size and visibility for each node (default true).
    #[serde(default)]
    pub include_details: Option<bool>,
    /// Levels below the starting node to include (default 10). Deeper nodes are summarised by `childCount`.
    #[serde(default, deserialize_with = "lenient_usize")]
    pub max_depth: Option<usize>,
    /// Maximum nodes (default 500), chosen breadth-first so every top-level layer is listed
    /// before deeper ones. A truncated result reports `truncated`, `nodesReturned` and `nodesWithinMaxDepth`.
    #[serde(default, deserialize_with = "lenient_usize")]
    pub max_nodes: Option<usize>,
    #[serde(flatten)]
    pub shape: StructureShapeParams,
}

/// Options shared by getPageStructure and getDocumentStructure.
#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StructureShapeParams {
    /// Only keep these fields on each node, e.g. `["id", "name", "text"]`. The hierarchy (`children`) is always kept; naming `position`, `size` or `isVisible` includes them.
    #[serde(default)]
    pub fields: Option<Vec<String>>,
    /// Drop these fields from each node, e.g. `["position", "size"]`.
    #[serde(default)]
    pub exclude_fields: Option<Vec<String>>,
    /// Collapse adjacent leaf siblings with the same type, name and text into one entry with a `count` (default false).
    #[serde(default)]
    pub group_similar: Option<bool>,
    /// Include the text of text layers, after instance overrides (default false).
    #[serde(default)]
    pub include_text: Option<bool>,
    /// Show the layers inside symbol instances, with the instance's text, visibility and symbol-swap overrides applied (default false). Instances then name their `master`, and layers inside them list their `overrides`.
    #[serde(default)]
    pub expand_instances: Option<bool>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DocumentStructureParams {
    /// Include position, size and visibility for each node (default false).
    #[serde(default)]
    pub include_details: Option<bool>,
    /// Maximum nodes per page (default 200), chosen breadth-first so every top-level layer is
    /// listed before deeper ones. Truncated pages report `truncated`, `nodesReturned` and `nodesWithinMaxDepth`.
    #[serde(default, deserialize_with = "lenient_usize")]
    pub max_nodes_per_page: Option<usize>,
    /// Return per-page node counts by type and the top-level layers instead of the hierarchy (default false).
    #[serde(default)]
    pub summary_mode: Option<bool>,
    /// Levels below each page to include (default 3).
    #[serde(default, deserialize_with = "lenient_usize")]
    pub max_depth: Option<usize>,
    #[serde(flatten)]
    pub shape: StructureShapeParams,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PaginationParams {
    /// Maximum number of results to return (default 100).
    #[serde(default, deserialize_with = "lenient_usize")]
    pub limit: Option<usize>,
    /// Number of results to skip (default 0).
    #[serde(default, deserialize_with = "lenient_usize")]
    pub offset: Option<usize>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SymbolInstancesParams {
    /// Only instances of this symbol (the master's symbolID).
    #[serde(rename = "symbolID", default)]
    pub symbol_id: Option<String>,
    /// Maximum number of results to return (default 100).
    #[serde(default, deserialize_with = "lenient_usize")]
    pub limit: Option<usize>,
    /// Number of results to skip (default 0).
    #[serde(default, deserialize_with = "lenient_usize")]
    pub offset: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct SymbolIdParams {
    /// The symbolID shared by a symbol master and its instances.
    #[serde(rename = "symbolID")]
    pub symbol_id: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InstanceIdParams {
    /// The ID of the symbol instance.
    pub instance_id: String,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DesignTokensParams {
    /// Only this kind: "swatches" (colour variables), "textStyles", "layerStyles" or "fonts" (the font families and weights the text uses, for loading web fonts). Default: all.
    #[serde(rename = "type", default)]
    pub kind: Option<TokenKind>,
    /// Only tokens whose name contains this text (case-insensitive), e.g. "Brand/".
    #[serde(default)]
    pub name_contains: Option<String>,
    /// "json" (default) for values, or "css" for colour variables as custom properties on
    /// :root and text and layer styles as .text-* and .style-* classes.
    #[serde(default)]
    pub format: Option<TokenFormat>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum TokenFormat {
    #[default]
    Json,
    Css,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ExportAssetsParams {
    /// The folder to write into, created if missing, e.g. `./public/assets` (relative to where the server runs; `~` is expanded).
    pub directory: String,
    /// Only assets below this node, including the symbols its instances show. Default: every page.
    #[serde(default)]
    pub node_id: Option<String>,
    /// "images" (the original images, as stored), "presets" (layers with Sketch export presets, rendered as PNG, SVG, JPG or WebP) or "all" (default).
    #[serde(default)]
    pub kind: Option<ExportKind>,
    /// Replace files that already exist (default false: they are skipped and listed).
    #[serde(default)]
    pub overwrite: Option<bool>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ExportKind {
    Images,
    Presets,
    #[default]
    All,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NodeCssParams {
    /// The ID of the node.
    pub node_id: String,
    /// Levels of descendants to include (default 2; 0 = the node only).
    #[serde(default, deserialize_with = "lenient_usize")]
    pub max_depth: Option<usize>,
    /// Maximum number of rules (default 200).
    #[serde(default, deserialize_with = "lenient_usize")]
    pub max_nodes: Option<usize>,
    /// Include the layers inside symbol instances, as each instance shows them (default false).
    #[serde(default)]
    pub expand_instances: Option<bool>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ComponentSpecParams {
    /// The symbolID of any variant in the set.
    #[serde(rename = "symbolID", default)]
    pub symbol_id: Option<String>,
    /// Or the variant set's name, e.g. "Button".
    #[serde(default)]
    pub name: Option<String>,
    /// Levels of layers inside each variant to compare (default 3).
    #[serde(default, deserialize_with = "lenient_usize")]
    pub max_depth: Option<usize>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NodesSummaryParams {
    /// Limit the summary to this page (or any node's descendants).
    #[serde(default)]
    pub page_id: Option<String>,
    /// How to group nodes (default "type").
    #[serde(default)]
    pub group_by: Option<GroupBy>,
    /// Include largest-group and distribution statistics (default true).
    #[serde(default)]
    pub include_stats: Option<bool>,
    /// Sample nodes listed per group (default 5).
    #[serde(default, deserialize_with = "lenient_usize")]
    pub max_samples: Option<usize>,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ImageFormat {
    #[default]
    Png,
    Svg,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RenderParams {
    /// The ID of the node to render. Pages render all their visible content.
    pub node_id: String,
    /// "png" (default) returns an image the model can see; "svg" returns SVG markup as text (images become placeholders).
    #[serde(default)]
    pub format: Option<ImageFormat>,
    /// Pixel density for PNG output (default 1, e.g. 2 for retina detail).
    #[serde(default, deserialize_with = "lenient_f64")]
    pub scale: Option<f64>,
    /// Longest PNG side in pixels; the scale is reduced to fit (default 1568).
    #[serde(default, deserialize_with = "lenient_usize")]
    pub max_size: Option<usize>,
    /// Only this part of the node, in points from its top-left corner, e.g. `{"x": 0, "y": 1600, "width": 390, "height": 800}` to see a tall screen in full-size slices.
    #[serde(default)]
    pub region: Option<RegionParams>,
    /// For SVG: draw tinted icons and graphics with `currentColor` instead of a filter, so CSS `color` sets their colour (default false).
    #[serde(default)]
    pub current_color: Option<bool>,
}

#[derive(Debug, Clone, Copy, Deserialize, schemars::JsonSchema)]
pub(crate) struct RegionParams {
    #[serde(deserialize_with = "lenient_f64_required")]
    pub x: f64,
    #[serde(deserialize_with = "lenient_f64_required")]
    pub y: f64,
    #[serde(deserialize_with = "lenient_f64_required")]
    pub width: f64,
    #[serde(deserialize_with = "lenient_f64_required")]
    pub height: f64,
}

/// Writes whole-valued floats as integers (`12` rather than `12.0`): most Sketch coordinates
/// are whole numbers, and the shorter form saves tokens.
fn compact_numbers(v: &Value) -> Value {
    match v {
        Value::Number(n) => match n.as_f64() {
            Some(f) if n.is_f64() && f.fract() == 0.0 && f.abs() < 9_007_199_254_740_992.0 => json!(f as i64),
            _ => v.clone(),
        },
        Value::Array(items) => Value::Array(items.iter().map(compact_numbers).collect()),
        Value::Object(map) => Value::Object(map.iter().map(|(k, v)| (k.clone(), compact_numbers(v))).collect()),
        other => other.clone(),
    }
}

impl StructureShapeParams {
    fn options(self, include_details: bool, max_depth: usize, max_nodes: usize) -> StructureOptions {
        StructureOptions {
            include_details,
            max_depth,
            max_nodes,
            fields: self.fields,
            exclude_fields: self.exclude_fields,
            group_similar: self.group_similar.unwrap_or(false),
            include_text: self.include_text.unwrap_or(false),
            expand_instances: self.expand_instances.unwrap_or(false),
        }
    }
}

fn expand_home(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(path)
}

impl SketchServer {
    pub fn new() -> Self {
        let max_response_bytes = std::env::var("SKETCH_MCP_MAX_RESPONSE_BYTES")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(DEFAULT_MAX_RESPONSE_BYTES);
        Self {
            document: Arc::default(),
            max_response_bytes,
            file_writes: true,
            tool_router: Self::tool_router(),
        }
    }

    /// Turns off the tools that write files (exportAssets).
    pub fn without_file_writes(mut self) -> Self {
        self.file_writes = false;
        self
    }

    pub fn with_max_response_bytes(mut self, bytes: usize) -> Self {
        self.max_response_bytes = bytes;
        self
    }

    pub fn document(&self) -> Option<Arc<Document>> {
        self.document.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn set_document(&self, doc: Document) -> Arc<Document> {
        let doc = Arc::new(doc);
        *self.document.write().unwrap_or_else(PoisonError::into_inner) = Some(doc.clone());
        doc
    }

    fn require_document(&self) -> Result<Arc<Document>, String> {
        self.document()
            .ok_or_else(|| "No Sketch file loaded. Call loadSketchByPath (or loadSketchByConfig) first.".to_string())
    }

    fn json_response(&self, value: &Value, hint: &str) -> ToolResult {
        let text =
            serde_json::to_string(&compact_numbers(value)).map_err(|e| format!("Failed to serialise result: {e}"))?;
        self.text_response(text, hint)
    }

    /// `hint` names the tool's own options that make its result smaller.
    fn text_response(&self, text: String, hint: &str) -> ToolResult {
        if self.max_response_bytes > 0 && text.len() > self.max_response_bytes {
            return Err(format!(
                "The result is {} KiB, over the {} KiB response limit. Narrow the request ({hint}) or raise \
                 SKETCH_MCP_MAX_RESPONSE_BYTES.",
                text.len().div_ceil(1024),
                self.max_response_bytes / 1024
            ));
        }
        Ok(CallToolResult::success(vec![ContentBlock::text(text)]))
    }

    /// Runs a query against the loaded document on the blocking pool.
    async fn query<F>(&self, f: F) -> ToolResult
    where
        F: FnOnce(&Document) -> Result<Value, String> + Send + 'static,
    {
        self.query_with_hint("a smaller limit, or a filter", f).await
    }

    async fn query_with_hint<F>(&self, hint: &str, f: F) -> ToolResult
    where
        F: FnOnce(&Document) -> Result<Value, String> + Send + 'static,
    {
        let doc = self.require_document()?;
        let value = tokio::task::spawn_blocking(move || f(&doc))
            .await
            .map_err(|e| format!("Internal error: {e}"))??;
        self.json_response(&value, hint)
    }

    async fn load(&self, load: impl FnOnce() -> anyhow::Result<Document> + Send + 'static) -> ToolResult {
        let doc = tokio::task::spawn_blocking(load)
            .await
            .map_err(|e| format!("Internal error: {e}"))?
            .map_err(|e| format!("Failed to load Sketch file: {e:#}"))?;
        let doc = self.set_document(doc);
        // Not size-capped: the document is loaded either way, and reporting an error would mislead.
        let text = serde_json::to_string(&analysis::load_summary(&doc)).map_err(|e| e.to_string())?;
        Ok(CallToolResult::success(vec![ContentBlock::text(text)]))
    }
}

#[tool_router(router = tool_router)]
impl SketchServer {
    #[tool(
        name = "loadSketchByPath",
        description = "Load a Sketch design: a .sketch file, an unzipped Sketch directory, or a Sketch JSON file. Must be called before the other tools. Returns the page list and layer counts."
    )]
    async fn load_sketch_by_path(&self, Parameters(p): Parameters<LoadPathParams>) -> ToolResult {
        let path = expand_home(&p.path);
        self.load(move || loader::load_path(&path)).await
    }

    #[tool(
        name = "loadSketchByConfig",
        description = "Load a Sketch document from a JSON object of the form {\"document\": {\"pages\": [...]}} instead of a file."
    )]
    async fn load_sketch_by_config(&self, Parameters(p): Parameters<LoadConfigParams>) -> ToolResult {
        self.load(move || loader::load_config(&p.cfg)).await
    }

    #[tool(
        name = "listPages",
        description = "List all pages with their IDs and layer counts.",
        annotations(read_only_hint = true)
    )]
    async fn list_pages(&self) -> ToolResult {
        self.query(|doc| Ok(analysis::list_pages(doc))).await
    }

    #[tool(
        name = "getNodesSummary",
        description = "Summarise nodes grouped by type, style, position or size, with counts and a few samples per group. The cheapest way to understand a document; start here.",
        annotations(read_only_hint = true)
    )]
    async fn get_nodes_summary(&self, Parameters(p): Parameters<NodesSummaryParams>) -> ToolResult {
        self.query(move |doc| {
            let page = p.page_id.as_deref().map(|id| analysis::resolve(doc, id)).transpose()?;
            Ok(analysis::nodes_summary(
                doc,
                page,
                p.group_by.unwrap_or(GroupBy::Type),
                p.include_stats.unwrap_or(true),
                p.max_samples.unwrap_or(5),
            ))
        })
        .await
    }

    #[tool(
        name = "getDocumentStructure",
        description = "Get the layer hierarchy of every page, limited by maxDepth and maxNodesPerPage. Use fields/excludeFields or summaryMode to keep the result small.",
        annotations(read_only_hint = true)
    )]
    async fn get_document_structure(&self, Parameters(p): Parameters<DocumentStructureParams>) -> ToolResult {
        let opts = DocumentStructureOptions {
            structure: p.shape.options(
                p.include_details.unwrap_or(false),
                p.max_depth.unwrap_or(3),
                p.max_nodes_per_page.unwrap_or(200),
            ),
            summary_mode: p.summary_mode.unwrap_or(false),
        };
        self.query_with_hint(
            "a smaller maxDepth or maxNodesPerPage, fields, or summaryMode",
            move |doc| Ok(analysis::document_structure(doc, &opts)),
        )
        .await
    }

    #[tool(
        name = "getPageStructure",
        description = "Get the layer hierarchy below a page (or any node), with positions and sizes. Children are in Sketch's layer-list order: the topmost layer first, which is also the order of a stack's items. With expandInstances the layers inside components are shown with their overrides, and includeText adds the text of text layers, so a screen's content can be read in one call.",
        annotations(read_only_hint = true)
    )]
    async fn get_page_structure(&self, Parameters(p): Parameters<PageStructureParams>) -> ToolResult {
        let opts = p.shape.options(
            p.include_details.unwrap_or(true),
            p.max_depth.unwrap_or(10),
            p.max_nodes.unwrap_or(500),
        );
        self.query_with_hint("a smaller maxDepth or maxNodes, or fields", move |doc| {
            let idx = analysis::resolve(doc, &p.page_id)?;
            Ok(analysis::page_structure(doc, idx, &opts))
        })
        .await
    }

    #[tool(
        name = "listNodes",
        description = "List nodes across the whole document in document order, optionally filtered by type and name. Paginated with limit/offset; `total` is the number of matches.",
        annotations(read_only_hint = true)
    )]
    async fn list_nodes(&self, Parameters(p): Parameters<ListNodesParams>) -> ToolResult {
        self.query(move |doc| {
            Ok(analysis::list_nodes(
                doc,
                p.kind.as_deref(),
                p.name_contains.as_deref(),
                p.limit.unwrap_or(50),
                p.offset.unwrap_or(0),
            ))
        })
        .await
    }

    #[tool(
        name = "listNodesByPage",
        description = "List the nodes inside a page (or any container), optionally filtered by type and name. Paginated with limit/offset; `total` is the number of matches.",
        annotations(read_only_hint = true)
    )]
    async fn list_nodes_by_page(&self, Parameters(p): Parameters<ListNodesByPageParams>) -> ToolResult {
        self.query(move |doc| {
            let page = analysis::resolve(doc, &p.page_id)?;
            Ok(analysis::list_nodes_by_page(
                doc,
                page,
                p.kind.as_deref(),
                p.name_contains.as_deref(),
                p.limit.unwrap_or(50),
                p.offset.unwrap_or(0),
            ))
        })
        .await
    }

    #[tool(
        name = "findNodesByName",
        description = "Find nodes whose name contains the given text (case-insensitive), or matches exactly with exact=true. Each result includes its layer path. Paginated with limit/offset. To find a layer by the text it shows, use findNodesByText.",
        annotations(read_only_hint = true)
    )]
    async fn find_nodes_by_name(&self, Parameters(p): Parameters<FindByNameParams>) -> ToolResult {
        self.query(move |doc| {
            Ok(analysis::find_nodes_by_name(
                doc,
                &p.name,
                p.exact.unwrap_or(false),
                p.limit.unwrap_or(10),
                p.offset.unwrap_or(0),
            ))
        })
        .await
    }

    #[tool(
        name = "findNodesByText",
        description = "Find text layers by the text they show (case-insensitive substring), including text inside symbol instances after overrides, e.g. a button label. A hit inside an instance gives the instance (`instanceId`, `instanceName`) and the master's text layer (`id`). Paginated with limit/offset.",
        annotations(read_only_hint = true)
    )]
    async fn find_nodes_by_text(&self, Parameters(p): Parameters<FindByTextParams>) -> ToolResult {
        self.query(move |doc| {
            let root = p.page_id.as_deref().map(|id| analysis::resolve(doc, id)).transpose()?;
            Ok(analysis::find_nodes_by_text(
                doc,
                &p.text,
                root,
                p.limit.unwrap_or(20),
                p.offset.unwrap_or(0),
            ))
        })
        .await
    }

    #[tool(
        name = "getNodeInfo",
        description = "Get full details of one node: position, size, opacity, fills, borders, shadows, text content and fonts, corner radii, symbol data and child IDs. For Sketch 2025+ files also its kind (frame, graphic, group), stack layout (direction, gap, padding, alignment), sizing (fixed/fit/fill), clipping, shared style, variant properties, and colour variable names on colours. To ask about a layer inside a symbol instance as that instance shows it, use the compound id `<instanceId>/<layerId>`: text, visibility, colours and size then reflect the instance's overrides.",
        annotations(read_only_hint = true)
    )]
    async fn get_node_info(&self, Parameters(p): Parameters<NodeIdParams>) -> ToolResult {
        self.query(move |doc| analysis::node_info_by_id(doc, &p.node_id)).await
    }

    #[tool(
        name = "getMultipleNodeInfo",
        description = "Get full details for up to 100 nodes in one call. Compound IDs `<instanceId>/<layerId>` show layers inside instances with their overrides. Unknown IDs are listed in `notFound`.",
        annotations(read_only_hint = true)
    )]
    async fn get_multiple_node_info(&self, Parameters(p): Parameters<MultipleNodeParams>) -> ToolResult {
        if p.node_ids.len() > 100 {
            return Err("At most 100 node IDs are allowed per request".into());
        }
        self.query(move |doc| Ok(analysis::multiple_node_info(doc, &p.node_ids)))
            .await
    }

    #[tool(
        name = "getNodePosition",
        description = "Get a node's position relative to its parent, its size, and its absolute position on the page.",
        annotations(read_only_hint = true)
    )]
    async fn get_node_position(&self, Parameters(p): Parameters<NodeIdParams>) -> ToolResult {
        self.query(move |doc| Ok(analysis::node_position(doc, analysis::resolve(doc, &p.node_id)?)))
            .await
    }

    #[tool(
        name = "getDesignTokens",
        description = "List the colour variables (swatches) and shared text and layer styles of the document and the libraries it uses, with their values, and the font families and weights its text uses. Colours elsewhere name the swatch they come from.",
        annotations(read_only_hint = true)
    )]
    async fn get_design_tokens(&self, Parameters(p): Parameters<DesignTokensParams>) -> ToolResult {
        if p.format.unwrap_or_default() == TokenFormat::Css {
            let doc = self.require_document()?;
            let css = tokio::task::spawn_blocking(move || analysis::tokens_css(&doc, p.name_contains.as_deref()))
                .await
                .map_err(|e| format!("Internal error: {e}"))?;
            return self.text_response(css, "a type or nameContains");
        }
        self.query(move |doc| Ok(analysis::design_tokens(doc, p.kind, p.name_contains.as_deref())))
            .await
    }

    #[tool(
        name = "getNodeCss",
        description = "CSS for a node and its descendants in reading order: stacks as flexbox, sizing as widths or flex, fills, borders, radii, shadows and text styles, with colour variables as var(--name). Instances are not expanded unless expandInstances is set (see also getComponentSpec). A starting point for implementation, not pixel-exact.",
        annotations(read_only_hint = true)
    )]
    async fn get_node_css(&self, Parameters(p): Parameters<NodeCssParams>) -> ToolResult {
        self.query_with_hint("a smaller maxDepth or maxNodes", move |doc| {
            let idx = analysis::resolve(doc, &p.node_id)?;
            Ok(analysis::node_css(
                doc,
                idx,
                p.max_depth.unwrap_or(2),
                p.max_nodes.unwrap_or(200).max(1),
                p.expand_instances.unwrap_or(false),
            ))
        })
        .await
    }

    #[tool(
        name = "getComponentSpec",
        description = "A component's variant set as a spec: its properties and values (e.g. Size: Small, Medium), the CSS shared by every variant, and per variant only the CSS that differs, by layer path. Give the symbolID of any variant, or the set's name. A symbol outside any variant set gives a spec with one variant, marked `standalone`.",
        annotations(read_only_hint = true)
    )]
    async fn get_component_spec(&self, Parameters(p): Parameters<ComponentSpecParams>) -> ToolResult {
        self.query(move |doc| {
            analysis::component_spec(doc, p.symbol_id.as_deref(), p.name.as_deref(), p.max_depth.unwrap_or(3))
        })
        .await
    }

    #[tool(
        name = "getSymbolMasters",
        description = "List symbol masters (reusable components), including library symbols, with their child layer IDs and, for variants, their variant set and property values (e.g. Size: Small). Paginated.",
        annotations(read_only_hint = true)
    )]
    async fn get_symbol_masters(&self, Parameters(p): Parameters<PaginationParams>) -> ToolResult {
        self.query(move |doc| {
            Ok(analysis::symbol_masters(
                doc,
                p.limit.unwrap_or(100),
                p.offset.unwrap_or(0),
            ))
        })
        .await
    }

    #[tool(
        name = "getSymbolInstances",
        description = "List symbol instances with their override values, optionally only those of one symbolID. Paginated.",
        annotations(read_only_hint = true)
    )]
    async fn get_symbol_instances(&self, Parameters(p): Parameters<SymbolInstancesParams>) -> ToolResult {
        self.query(move |doc| {
            Ok(analysis::symbol_instances(
                doc,
                p.symbol_id.as_deref(),
                p.limit.unwrap_or(100),
                p.offset.unwrap_or(0),
            ))
        })
        .await
    }

    #[tool(
        name = "getSymbolMasterBySymbolID",
        description = "Get the symbol master (local or from a library) for a symbolID, with full node details.",
        annotations(read_only_hint = true)
    )]
    async fn get_symbol_master_by_symbol_id(&self, Parameters(p): Parameters<SymbolIdParams>) -> ToolResult {
        self.query(move |doc| analysis::symbol_master_by_symbol_id(doc, &p.symbol_id))
            .await
    }

    #[tool(
        name = "getSymbolInstanceStyles",
        description = "Get a symbol instance's own style, its override values, and its master's style.",
        annotations(read_only_hint = true)
    )]
    async fn get_symbol_instance_styles(&self, Parameters(p): Parameters<InstanceIdParams>) -> ToolResult {
        self.query(move |doc| analysis::symbol_instance_styles(doc, analysis::resolve(doc, &p.instance_id)?))
            .await
    }

    #[tool(
        name = "exportAssets",
        description = "Write the document's assets to a folder for building from the design: every image exactly as stored (bitmap layers, image fills and image overrides, deduplicated, in their original format and size), and layers with Sketch export presets rendered as PNG, SVG, JPG or WebP at the preset's scale, honouring shouldTrim, includedLayerIds and absolute sizes; PDF, TIFF and EPS presets are skipped with a reason. Returns each file with the layers that use it. Existing files are kept unless overwrite is set. Not available when the server runs over HTTP.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn export_assets(&self, Parameters(p): Parameters<ExportAssetsParams>) -> ToolResult {
        if !self.file_writes {
            return Err(
                "exportAssets writes files, which this server does not allow over HTTP. Run it over stdio.".into(),
            );
        }
        let kind = p.kind.unwrap_or_default();
        let directory = expand_home(&p.directory);
        let overwrite = p.overwrite.unwrap_or(false);
        self.query(move |doc| {
            let root = p.node_id.as_deref().map(|id| analysis::resolve(doc, id)).transpose()?;
            crate::export::export_assets(
                doc,
                &crate::export::ExportOptions {
                    directory,
                    root,
                    images: kind != ExportKind::Presets,
                    presets: kind != ExportKind::Images,
                    overwrite,
                },
            )
        })
        .await
    }

    #[tool(
        name = "renderNodeAsBase64",
        description = "Render a node (frame, artboard, group, symbol, shape, text, or a whole page) as an image so you can see what it looks like. PNG by default; use format \"svg\" for SVG markup. Use region to see part of a tall screen at full size, and currentColor for SVG icons whose colour CSS can set.",
        annotations(read_only_hint = true)
    )]
    async fn render_node(&self, Parameters(p): Parameters<RenderParams>) -> ToolResult {
        let doc = self.require_document()?;
        let opts = RenderOptions {
            format: match p.format.unwrap_or_default() {
                ImageFormat::Png => Format::Png,
                ImageFormat::Svg => Format::Svg,
            },
            scale: p.scale.unwrap_or(1.0),
            max_size: p.max_size.unwrap_or(1568).clamp(16, 8192) as u32,
        };
        let id = p.node_id.clone();
        let (rendered, meta) = tokio::task::spawn_blocking(move || {
            let idx = analysis::resolve(&doc, &id)?;
            let region = p.region.map(|r| crate::sketch::raw::Frame {
                x: r.x,
                y: r.y,
                width: r.width,
                height: r.height,
            });
            let extras = render::RenderExtras {
                region,
                current_color: p.current_color.unwrap_or(false),
                ..Default::default()
            };
            let rendered = render::render_with(&doc, idx, &opts, &extras)?;
            let node = doc.node(idx);
            let mut meta = json!({
                "nodeId": id,
                "name": node.name(),
                "type": node.class(),
                "format": if opts.format == Format::Png { "png" } else { "svg" },
                "width": rendered.width,
                "height": rendered.height,
            });
            if let Some(png) = &rendered.png {
                meta["pixelWidth"] = json!(png.width);
                meta["pixelHeight"] = json!(png.height);
                meta["scale"] = json!((png.scale * 1000.0).round() / 1000.0);
            }
            if let Some(r) = region {
                meta["region"] = json!({"x": r.x, "y": r.y, "width": rendered.width, "height": rendered.height});
            }
            if !rendered.warnings.is_empty() {
                meta["warnings"] = json!(rendered.warnings);
            }
            Ok::<_, String>((rendered, meta))
        })
        .await
        .map_err(|e| format!("Internal error: {e}"))??;
        let meta = serde_json::to_string(&meta).map_err(|e| e.to_string())?;
        if let Some(png) = rendered.png {
            let data = base64::engine::general_purpose::STANDARD.encode(&png.data);
            Ok(CallToolResult::success(vec![
                ContentBlock::image(data, "image/png"),
                ContentBlock::text(meta),
            ]))
        } else {
            let svg = self.text_response(rendered.svg, "a smaller node or a region")?;
            let mut content = vec![ContentBlock::text(meta)];
            content.extend(svg.content);
            Ok(CallToolResult::success(content))
        }
    }
}

#[tool_handler(
    router = self.tool_router,
    name = "sketch-mcp-server",
    instructions = "Reads Sketch design files. Workflow: 1) loadSketchByPath. 2) getNodesSummary or listPages for an overview. 3) getDocumentStructure / getPageStructure (keep maxDepth small), findNodesByName or findNodesByText to locate layers. To read a screen's content, call getPageStructure on it with expandInstances and includeText: components are shown with their texts and overrides. 4) getNodeInfo / getMultipleNodeInfo for exact styles, text and geometry. 5) renderNodeAsBase64 to see a frame or component; use region for slices of a tall screen. getDesignTokens lists colour variables, shared styles and the fonts in use (format css for a stylesheet); getNodeCss (with expandInstances) and getComponentSpec give CSS for screens and components; exportAssets writes the original images and export presets into a folder. Children are listed topmost layer first, which is a stack's order. In Sketch 2025+ files screens are frames (type group, kind frame), and listNodes accepts kinds such as frame or graphic as its type. Positions are relative to the parent layer; getNodePosition also gives page coordinates."
)]
impl ServerHandler for SketchServer {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lenient_numbers() {
        let p: ListNodesParams = serde_json::from_value(json!({"limit": 10.0, "offset": "5"})).unwrap();
        assert_eq!((p.limit, p.offset), (Some(10), Some(5)));
        assert!(serde_json::from_value::<ListNodesParams>(json!({"limit": -1})).is_err());
        assert!(serde_json::from_value::<ListNodesParams>(json!({"limit": 1.5})).is_err());
        let r: RenderParams = serde_json::from_value(json!({"nodeId": "x", "scale": "2"})).unwrap();
        assert_eq!(r.scale, Some(2.0));
    }

    #[test]
    fn whole_floats_become_integers() {
        let v = compact_numbers(&json!({"a": 12.0, "b": [0.5, -3.0], "c": 7, "d": "1.0", "e": -0.0}));
        assert_eq!(
            serde_json::to_string(&v).unwrap(),
            r#"{"a":12,"b":[0.5,-3],"c":7,"d":"1.0","e":0}"#
        );
    }

    #[test]
    fn home_expansion() {
        if let Some(home) = std::env::var_os("HOME") {
            assert_eq!(expand_home("~/a.sketch"), PathBuf::from(home).join("a.sketch"));
        }
        assert_eq!(expand_home("/abs/a.sketch"), PathBuf::from("/abs/a.sketch"));
    }

    #[tokio::test]
    async fn export_is_refused_without_file_writes() {
        let server = SketchServer::new().without_file_writes();
        let p = ExportAssetsParams {
            directory: std::env::temp_dir().display().to_string(),
            node_id: None,
            kind: None,
            overwrite: None,
        };
        let err = server.export_assets(Parameters(p)).await.unwrap_err();
        assert!(err.contains("HTTP"), "{err}");
    }

    #[tokio::test]
    async fn tools_require_a_document_and_cap_responses() {
        let server = SketchServer::new().with_max_response_bytes(64);
        let err = server.list_pages().await.unwrap_err();
        assert!(err.contains("loadSketchByPath"));
        let cfg = json!({"document": {"pages": [{"_class": "page", "do_objectID": "P", "name": "A very long page name that makes the result exceed the limit"}]}});
        let loaded = server
            .load_sketch_by_config(Parameters(LoadConfigParams { cfg }))
            .await
            .unwrap();
        assert_ne!(loaded.is_error, Some(true), "load results are never capped");
        let err = server.list_pages().await.unwrap_err();
        assert!(err.contains("response limit"), "{err}");
    }
}
