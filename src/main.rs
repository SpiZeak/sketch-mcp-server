use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use rmcp::ServiceExt;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::{StreamableHttpServerConfig, StreamableHttpService};
use sketch_mcp_server::SketchServer;
use tracing_subscriber::EnvFilter;

const USAGE: &str = "\
sketch-mcp-server: an MCP server for Sketch design files

USAGE:
    sketch-mcp-server                        Serve MCP over stdio (default)
    sketch-mcp-server --http [ADDR]          Serve MCP over Streamable HTTP at http://ADDR/mcp
                                             (default ADDR 127.0.0.1:3000)
OPTIONS:
    --allow-host HOST    With --http, also accept this Host header (repeatable). Only
                         localhost names are accepted by default, which blocks DNS rebinding.
    -h, --help           Print this help
    -V, --version        Print the version

ENVIRONMENT:
    SKETCH_MCP_MAX_RESPONSE_BYTES   Cap on JSON tool results (default 262144; 0 = unlimited)
    SKETCH_MCP_FONT_DIRS            Extra font folders for rendering, separated like PATH
    RUST_LOG                       Log filter for stderr, e.g. sketch_mcp_server=debug
";

enum Mode {
    Stdio,
    Http {
        addr: SocketAddr,
        allowed_hosts: Vec<String>,
    },
}

fn parse_args() -> Result<Option<Mode>> {
    let mut args = std::env::args().skip(1).peekable();
    let mut http: Option<SocketAddr> = None;
    let mut allowed_hosts = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print!("{USAGE}");
                return Ok(None);
            }
            "-V" | "--version" => {
                println!("sketch-mcp-server {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--http" => {
                let addr = match args.peek() {
                    Some(next) if !next.starts_with("--") => args.next().expect("peeked"),
                    _ => "127.0.0.1:3000".to_string(),
                };
                http = Some(
                    addr.parse()
                        .with_context(|| format!("Invalid address {addr:?} (expected e.g. 127.0.0.1:3000)"))?,
                );
            }
            "--allow-host" => {
                let Some(host) = args.next() else {
                    bail!("--allow-host needs a value")
                };
                allowed_hosts.push(host);
            }
            other => bail!("Unknown argument {other:?}\n\n{USAGE}"),
        }
    }
    Ok(Some(match http {
        Some(addr) => Mode::Http { addr, allowed_hosts },
        None if !allowed_hosts.is_empty() => bail!("--allow-host only applies with --http"),
        None => Mode::Stdio,
    }))
}

#[tokio::main]
async fn main() -> Result<()> {
    let Some(mode) = parse_args()? else { return Ok(()) };
    // stdout carries the protocol in stdio mode, so logs always go to stderr.
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("sketch_mcp_server=info,rmcp=warn")),
        )
        .init();

    match mode {
        Mode::Stdio => {
            tracing::info!("serving MCP over stdio");
            let service = SketchServer::new().serve(rmcp::transport::stdio_pipes()).await?;
            service.waiting().await?;
        }
        Mode::Http { addr, allowed_hosts } => serve_http(addr, allowed_hosts).await?,
    }
    Ok(())
}

async fn serve_http(addr: SocketAddr, extra_hosts: Vec<String>) -> Result<()> {
    let mut config = StreamableHttpServerConfig::default();
    if !extra_hosts.is_empty() {
        let mut hosts = config.allowed_hosts.clone();
        hosts.extend(extra_hosts);
        config = config.with_allowed_hosts(hosts);
    }
    if !addr.ip().is_loopback()
        && config
            .allowed_hosts
            .iter()
            .all(|h| ["localhost", "127.0.0.1", "::1"].contains(&h.as_str()))
    {
        tracing::warn!(
            "listening on {addr}, but only localhost Host headers are accepted; pass --allow-host for remote clients. \
             Note that loadSketchByPath can read any file this process can."
        );
    }
    // Each HTTP session gets its own server, so sessions never see each other's documents.
    let service: StreamableHttpService<SketchServer, LocalSessionManager> =
        StreamableHttpService::new(|| Ok(SketchServer::new().without_file_writes()), Arc::default(), config);
    let router = axum::Router::new().route_service("/mcp", service);
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("Failed to listen on {addr}"))?;
    tracing::info!("serving MCP over Streamable HTTP at http://{addr}/mcp");
    axum::serve(listener, router)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}
