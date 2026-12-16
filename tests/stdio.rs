//! End-to-end tests against the compiled binary over stdio.

use std::process::Stdio;
use std::time::Duration;

use base64::Engine;
use rmcp::ServiceExt;
use rmcp::model::CallToolRequestParams;
use rmcp::transport::TokioChildProcess;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_sketch-mcp-server");

fn fixture() -> String {
    format!("{}/tests/fixtures/test.sketch", env!("CARGO_MANIFEST_DIR"))
}

async fn read_message(lines: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>) -> Value {
    let line = tokio::time::timeout(Duration::from_secs(10), lines.next_line())
        .await
        .expect("response in time")
        .unwrap()
        .expect("a line");
    serde_json::from_str(&line).unwrap()
}

/// The TypeScript server split stdin chunks on newlines (corrupting messages split across
/// reads) and answered notifications. Both must work correctly here.
#[tokio::test]
async fn raw_jsonrpc_split_writes_and_notifications() {
    let mut child = Command::new(BIN)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();

    let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}}})
    .to_string()
        + "\n";
    let (a, b) = init.split_at(init.len() / 2);
    stdin.write_all(a.as_bytes()).await.unwrap();
    stdin.flush().await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    stdin.write_all(b.as_bytes()).await.unwrap();
    let resp = read_message(&mut lines).await;
    assert_eq!(resp["id"], 1);
    assert_eq!(resp["result"]["serverInfo"]["name"], "sketch-mcp-server");
    assert!(
        resp["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("loadSketchByPath")
    );

    // No reply may be sent for a notification, so the next line must answer the ping.
    let msgs = [
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}),
    ];
    for m in msgs {
        stdin.write_all(format!("{m}\n").as_bytes()).await.unwrap();
    }
    let resp = read_message(&mut lines).await;
    assert_eq!(resp["id"], 2);

    // Tool failures are tool results with isError, not JSON-RPC errors.
    let call = json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": {"name": "getNodeInfo", "arguments": {"nodeId": "nope"}}});
    stdin.write_all(format!("{call}\n").as_bytes()).await.unwrap();
    let resp = read_message(&mut lines).await;
    assert_eq!(resp["id"], 3);
    assert_eq!(resp["result"]["isError"], true);
    assert!(
        resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("No Sketch file loaded")
    );
}

fn text(result: &rmcp::model::CallToolResult, i: usize) -> Value {
    serde_json::from_str(&result.content[i].as_text().expect("text content").text).unwrap()
}

fn call(name: &'static str, arguments: Value) -> CallToolRequestParams {
    let Value::Object(map) = arguments else {
        panic!("arguments must be an object")
    };
    CallToolRequestParams::new(name).with_arguments(map)
}

#[tokio::test]
async fn full_workflow_with_rmcp_client() {
    let client = ().serve(TokioChildProcess::new(Command::new(BIN)).unwrap()).await.unwrap();

    let tools = client.list_all_tools().await.unwrap();
    let mut names: Vec<_> = tools.iter().map(|t| t.name.to_string()).collect();
    names.sort();
    assert_eq!(names.len(), 22, "{names:?}");
    for expected in [
        "loadSketchByPath",
        "getNodeInfo",
        "renderNodeAsBase64",
        "getSymbolInstanceStyles",
        "getDesignTokens",
        "getNodeCss",
        "getComponentSpec",
        "findNodesByText",
        "exportAssets",
    ] {
        assert!(names.iter().any(|n| n == expected), "missing {expected}");
    }

    let loaded = client
        .call_tool(call("loadSketchByPath", json!({"path": fixture()})))
        .await
        .unwrap();
    assert_ne!(loaded.is_error, Some(true));
    let summary = text(&loaded, 0);
    assert_eq!(summary["pages"], 2);

    let listed = client
        .call_tool(call("listNodes", json!({"type": "text", "limit": 3.0, "offset": "1"})))
        .await
        .unwrap();
    let listed = text(&listed, 0);
    assert_eq!(listed["nodes"].as_array().unwrap().len(), 3);
    assert!(listed["total"].as_u64().unwrap() > 3);
    let text_id = listed["nodes"][0]["id"].as_str().unwrap().to_string();

    let info = client
        .call_tool(call("getNodeInfo", json!({"nodeId": text_id})))
        .await
        .unwrap();
    assert_eq!(text(&info, 0)["type"], "text");

    let artboards = text(
        &client
            .call_tool(call("listNodes", json!({"type": "artboard", "limit": 1})))
            .await
            .unwrap(),
        0,
    );
    let artboard = artboards["nodes"][0]["id"].as_str().unwrap().to_string();
    let image = client
        .call_tool(call("renderNodeAsBase64", json!({"nodeId": artboard, "maxSize": 400})))
        .await
        .unwrap();
    assert_ne!(image.is_error, Some(true));
    let img = image.content[0].as_image().expect("image content");
    assert_eq!(img.mime_type, "image/png");
    let bytes = base64::engine::general_purpose::STANDARD.decode(&img.data).unwrap();
    assert!(bytes.starts_with(b"\x89PNG"));
    let meta = text(&image, 1);
    assert!(meta["pixelWidth"].as_u64().unwrap() <= 400);

    let svg = client
        .call_tool(call("renderNodeAsBase64", json!({"nodeId": artboard, "format": "svg"})))
        .await
        .unwrap();
    assert!(svg.content[1].as_text().unwrap().text.starts_with("<svg"));

    // A Sketch 2025 document: design tokens and frames.
    let modern = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/modern");
    let loaded = client
        .call_tool(call("loadSketchByPath", json!({"path": modern})))
        .await
        .unwrap();
    assert_eq!(text(&loaded, 0)["designTokens"]["swatches"], 2);
    let tokens = client
        .call_tool(call(
            "getDesignTokens",
            json!({"type": "swatches", "nameContains": "brand"}),
        ))
        .await
        .unwrap();
    assert_eq!(text(&tokens, 0)["swatches"][0]["name"], "Brand/Primary");
    let frames = client
        .call_tool(call("listNodes", json!({"type": "frame"})))
        .await
        .unwrap();
    assert_eq!(text(&frames, 0)["nodes"][0]["kind"], "frame");

    let missing = client
        .call_tool(call("getNodePosition", json!({"nodeId": "missing"})))
        .await
        .unwrap();
    assert_eq!(missing.is_error, Some(true));

    client.cancel().await.unwrap();
}
