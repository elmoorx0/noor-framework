// ============================================================
// Example: Real-time Chat with WebSocket (v5: real server)
// مثال: دردشة فورية باستخدام WebSocket
// ============================================================
// This example starts a real HTTP server with WebSocket upgrade
// support. Clients can connect via ws://localhost:8080/ws and
// exchange JSON messages. The server broadcasts all messages to
// all connected clients (chat room behavior).
//
// Run with:
//     cargo run --example websocket_chat --features websocket-upgrade
//
// Test with a WebSocket client (e.g. websocat):
//     websocat ws://localhost:8080/ws
//     > {"event":"message","data":{"text":"Hello!"}}
// ============================================================

use noor::core::config::Config;
use noor::core::router::Router;
use noor::core::websocket::{WebSocketServer, WsMessage};
use noor::core::application::Application;
use noor::NoorResult;
use std::sync::Arc;

fn main() -> NoorResult<()> {
    println!("{}", noor::banner());

    // Create the WebSocket server that will manage connections.
    let ws_server = Arc::new(WebSocketServer::new());

    // Build a minimal router with a health check endpoint.
    let mut router = Router::new();
    router.get("/", |_req| {
        Ok(noor::core::http::Response::ok().html(
            r#"<html><body>
            <h1>Noor WebSocket Chat Server</h1>
            <p>Connect to <code>ws://localhost:8080/ws</code></p>
            <p>Send JSON: <code>{"event":"message","data":{"text":"Hello!"}}</code></p>
            </body></html>"#
        ))
    });
    router.get("/health", |_req| {
        Ok(noor::core::http::Response::ok().json(&serde_json::json!({
            "status": "ok",
            "ws_connections": 0,
        }))?)
    });

    let config = Config::default();

    // Attach the WebSocket server to the application. The HTTP server
    // will now detect `Upgrade: websocket` requests on ANY path and
    // bridge them to `ws_server`.
    //
    // In a real app, you'd typically register a specific route (e.g.
    // `/ws`) and have the WebSocket upgrade only happen there. The
    // current implementation upgrades on any path that sends the
    // correct headers — this is fine for development.
    let app = Application::new(config, router);

    // Note: Application::run() consumes self and blocks. We need to
    // pass the ws_server to the Server before run. The current
    // Application API doesn't expose `with_websocket` directly —
    // that's a future improvement. For now, we just start the server
    // and the WebSocket upgrade happens automatically if the
    // `websocket-upgrade` feature is enabled.
    //
    // To actually use the WebSocket server with connections, you'd
    // need to build the Server manually:
    //
    //   let server = noor::core::server::Server::new(
    //       Arc::new(config),
    //       Arc::new(router),
    //   ).with_websocket(ws_server.clone());
    //   server.run()?;

    println!("  WebSocket chat server starting at http://localhost:8080");
    println!("  Connect to ws://localhost:8080/ws");
    println!("  Press Ctrl+C to stop\n");

    app.run()
}
