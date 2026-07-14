// ============================================================
// Server - HTTP Server
// خادم HTTP
// ============================================================
// A real async HTTP server built on tokio + hyper 1.x.
// Converts incoming hyper requests into the framework's `Request` type,
// dispatches them through the `Router`, and converts the framework's
// `Response` back to a hyper response.
//
// خادم HTTP غير متزامن مبني على tokio و hyper.
// ============================================================

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request as HyperRequest, Response as HyperResponse};
use hyper_util::rt::TokioIo;
use tokio::net::TcpListener;
use tokio::task::JoinSet;

use crate::core::config::Config;
use crate::core::http::{Method, Request, Response, StatusCode};
use crate::core::router::Router;

/// The HTTP server
/// خادم HTTP
///
///
///   - Optional TLS termination via `tokio-rustls` (configured in
///     `Config.server.tls`).
///   - Optional HTTP/2 (configured in `Config.server.http2` or
///     `TlsConfig.enable_http2`; requires TLS).
///   - Real graceful shutdown: in-flight connections are tracked in a
///     `JoinSet` and given `graceful_shutdown_timeout` seconds to
///     finish before being forcibly aborted.
pub struct Server {
    config: Arc<Config>,
    router: Arc<Router>,
    /// Optional WebSocket server for handling `Upgrade: websocket`
    /// requests. When `Some`, incoming WebSocket upgrade requests are
    /// accepted, bridged to `tokio-tungstenite`, and the resulting
    /// `Connection` is registered on this `WebSocketServer`.
    ws_server: Option<Arc<crate::core::websocket::WebSocketServer>>,
}

impl Server {
    pub fn new(config: Arc<Config>, router: Arc<Router>) -> Self {
        Self {
            config,
            router,
            ws_server: None,
        }
    }

    /// Attach a `WebSocketServer` so the HTTP server can accept
    /// WebSocket upgrade requests. Without this, WebSocket upgrade
    /// requests receive a `426 Upgrade Required` response.
    pub fn with_websocket(mut self, ws: Arc<crate::core::websocket::WebSocketServer>) -> Self {
        self.ws_server = Some(ws);
        self
    }

    /// Run the server: bind, accept connections, and serve requests.
    ///
    /// This blocks the calling thread until the server is shut down
    /// (Ctrl+C / SIGTERM). Each connection is served on its own tokio
    /// task tracked in a `JoinSet` so we can drain them gracefully.
    pub fn run(&self) -> crate::NoorResult<()> {
        // Initialize tracing subscriber (idempotent — safe to call multiple
        // times). This enables the `tracing::info!` request logs emitted by
        // `handle_request`.
        let _ = tracing_subscriber::fmt()
            .with_env_filter(
                tracing_subscriber::EnvFilter::try_from_default_env()
                    .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
            )
            .with_target(false)
            .try_init();

        let host = &self.config.server.host;
        let port = self.config.server.port;
        let addr: SocketAddr = format!("{}:{}", host, port)
            .parse()
            .map_err(|e| crate::NoorError::Internal(format!("Invalid address: {}", e)))?;

        let scheme = if self.config.server.tls.is_some() { "https" } else { "http" };
        let h2_label = if self.config.server.http2
            || self.config.server.tls.as_ref().map(|t| t.enable_http2).unwrap_or(false)
        {
            " (HTTP/1.1 + HTTP/2)"
        } else {
            " (HTTP/1.1)"
        };

        println!("\n{}", crate::banner());
        println!("  Server running at {}://{}{}", scheme, addr, h2_label);
        println!("  Environment: {:?}", self.config.app.env);
        println!("  Workers: {}", self.config.server.workers);
        println!(
            "  Graceful shutdown: {}s",
            self.config.server.graceful_shutdown_timeout
        );
        println!("  Press Ctrl+C to stop\n");

        // Build a multi-threaded tokio runtime sized to the configured worker
        // count, defaulting to the number of logical CPUs.
        let worker_threads = if self.config.server.workers > 0 {
            self.config.server.workers
        } else {
            num_cpus_fallback()
        };

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(worker_threads)
            .enable_all()
            .build()
            .map_err(|e| crate::NoorError::Internal(format!("Tokio runtime error: {}", e)))?;

        runtime.block_on(async move {
            let listener = match TcpListener::bind(addr).await {
                Ok(l) => l,
                Err(e) => {
                    eprintln!("Failed to bind to {}: {}", addr, e);
                    return;
                }
            };

            // build the TLS acceptor once (if configured) so we
            // don't re-parse the cert/key on every connection.
            let tls_acceptor = match self.config.server.tls.as_ref() {
                Some(tls_cfg) => match build_tls_acceptor(tls_cfg) {
                    Ok(a) => Some(a),
                    Err(e) => {
                        eprintln!("Failed to build TLS acceptor: {}", e);
                        return;
                    }
                },
                None => None,
            };

            // a `JoinSet` tracks every spawned connection task so
            // we can wait for them to finish during graceful shutdown.
            let mut tasks: JoinSet<()> = JoinSet::new();

            let shutdown = tokio::signal::ctrl_c();
            tokio::pin!(shutdown);

            loop {
                tokio::select! {
                    _ = &mut shutdown => {
                        eprintln!("\n  Shutting down gracefully...");
                        break;
                    }
                    accept_result = listener.accept() => {
                        let (stream, peer) = match accept_result {
                            Ok(conn) => conn,
                            Err(e) => {
                                eprintln!("Accept error: {}", e);
                                continue;
                            }
                        };

                        let router = self.router.clone();
                        let config = self.config.clone();
                        let peer_ip = peer.ip().to_string();
                        let tls_acceptor = tls_acceptor.clone();
                        let ws_server = self.ws_server.clone();
                        let enable_h2 = self.config.server.http2
                            || self.config.server.tls.as_ref()
                                .map(|t| t.enable_http2).unwrap_or(false);

                        tasks.spawn(async move {
                            // If TLS is configured, perform the
                            // handshake first. If it fails (bad cert,
                            // client doesn't speak TLS, etc.), log
                            // and drop the connection.
                            //
                            // We split into two branches (TLS vs
                            // plain) because `tokio_rustls::TlsStream<TcpStream>`
                            // and `TcpStream` are different concrete
                            // types. Boxing into a single trait object
                            // would require an `AsyncRead + AsyncWrite`
                            // combined trait, which Rust doesn't allow
                            // for trait objects (only auto traits can
                            // be added). The duplication is small and
                            // keeps the code straightforward.
                            // serve the connection. We split into
                            // two branches (TLS vs plain) because
                            // `tokio_rustls::TlsStream<TcpStream>` and
                            // `TcpStream` are different concrete types.
                            // Within each branch, h2-enabled configs
                            // use hyper-util's `auto::Builder` (which
                            // auto-detects h1/h2 via ALPN); h1-only
                            // configs use `http1::Builder`.
                            //
                            // All four branches produce a
                            // `Result<(), Box<dyn Error + Send + Sync>>`
                            // so we can store the result in a single
                            // variable for the error log at the bottom.
                            let serve_result: Result<(), Box<dyn std::error::Error + Send + Sync>> =
                                if let Some(acceptor) = tls_acceptor {
                                    match acceptor.accept(stream).await {
                                        Ok(tls_stream) => {
                                            let io = TokioIo::new(tls_stream);
                                            if enable_h2 {
                                                hyper_util::server::conn::auto::Builder::new(
                                                    hyper_util::rt::TokioExecutor::new(),
                                                )
                                                .serve_connection_with_upgrades(
                                                    io,
                                                    service_fn(move |req| {
                                                        let router = router.clone();
                                                        let config = config.clone();
                                                        let peer_ip = peer_ip.clone();
                                                        let ws_server = ws_server.clone();
                                                        async move {
                                                            handle_request(req, router, config, Some(peer_ip), ws_server)
                                                                .await
                                                        }
                                                    }),
                                                )
                                                .await
                                                // auto::Builder's error type is already
                                                // `Box<dyn StdError + Send + Sync>`; no
                                                // map_err needed.
                                            } else {
                                                http1::Builder::new()
                                                    .keep_alive(true)
                                                    .serve_connection(
                                                        io,
                                                        service_fn(move |req| {
                                                            let router = router.clone();
                                                            let config = config.clone();
                                                            let peer_ip = peer_ip.clone();
                                                            let ws_server = ws_server.clone();
                                                            async move {
                                                                handle_request(req, router, config, Some(peer_ip), ws_server)
                                                                    .await
                                                            }
                                                        }),
                                                    )
                                                    .await
                                                    .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> {
                                                        Box::new(e) as Box<dyn std::error::Error + Send + Sync>
                                                    })
                                            }
                                        }
                                        Err(e) => {
                                            eprintln!(
                                                "TLS handshake failed from {}: {}",
                                                peer_ip, e
                                            );
                                            return;
                                        }
                                    }
                                } else {
                                    let io = TokioIo::new(stream);
                                    http1::Builder::new()
                                        .keep_alive(true)
                                        .serve_connection(
                                            io,
                                            service_fn(move |req| {
                                                let router = router.clone();
                                                let config = config.clone();
                                                let peer_ip = peer_ip.clone();
                                                let ws_server = ws_server.clone();
                                                async move {
                                                    handle_request(req, router, config, Some(peer_ip), ws_server)
                                                        .await
                                                }
                                            }),
                                        )
                                        .await
                                        .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> {
                                            Box::new(e) as Box<dyn std::error::Error + Send + Sync>
                                        })
                                };

                            if let Err(e) = serve_result {
                                eprintln!("Connection error: {}", e);
                            }
                        });
                    }
                }
            }

            // graceful shutdown — wait for in-flight connections
            // to finish, with a hard timeout. Connections that don't
            // finish in time are forcibly aborted.
            let timeout = std::time::Duration::from_secs(
                self.config.server.graceful_shutdown_timeout,
            );
            eprintln!(
                "  Waiting up to {:?} for {} in-flight connection(s)...",
                timeout,
                tasks.len()
            );

            let drain_start = std::time::Instant::now();
            while !tasks.is_empty() {
                // Race "next task finishes" against "timeout elapsed".
                let remaining = timeout.saturating_sub(drain_start.elapsed());
                if remaining.is_zero() {
                    eprintln!(
                        "  Graceful shutdown timeout reached; aborting {} connection(s).",
                        tasks.len()
                    );
                    tasks.abort_all();
                    break;
                }

                tokio::select! {
                    Some(_result) = tasks.join_next() => {
                        // One connection finished cleanly.
                    }
                    _ = tokio::time::sleep(remaining) => {
                        eprintln!(
                            "  Graceful shutdown timeout reached; aborting {} connection(s).",
                            tasks.len()
                        );
                        tasks.abort_all();
                        break;
                    }
                }
            }

            eprintln!("  Server stopped.");
        });

        Ok(())
    }
}

/// build a `tokio_rustls::server::TlsAcceptor` from a `TlsConfig`.
///
/// Loads the cert chain and private key from PEM files, configures
/// ALPN protocols (h2 + http/1.1 when `enable_http2` is true, just
/// http/1.1 otherwise), and returns an acceptor ready to wrap
/// incoming `TcpStream`s.
fn build_tls_acceptor(
    tls_cfg: &crate::core::config::TlsConfig,
) -> crate::NoorResult<tokio_rustls::TlsAcceptor> {
    use std::io::Cursor;

    // Read cert chain.
    let cert_pem = std::fs::read(&tls_cfg.cert_path).map_err(|e| {
        crate::NoorError::Internal(format!(
            "TLS: failed to read cert file `{}`: {}",
            tls_cfg.cert_path, e
        ))
    })?;
    let cert_chain: Vec<rustls::pki_types::CertificateDer<'static>> =
        rustls_pemfile::certs(&mut Cursor::new(cert_pem))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| {
                crate::NoorError::Internal(format!("TLS: failed to parse cert PEM: {}", e))
            })?
            .into_iter()
            .map(|c| c.into_owned())
            .collect();

    if cert_chain.is_empty() {
        return Err(crate::NoorError::Internal(
            "TLS: no certificates found in cert file".to_string(),
        ));
    }

    // Read private key.
    let key_pem = std::fs::read(&tls_cfg.key_path).map_err(|e| {
        crate::NoorError::Internal(format!(
            "TLS: failed to read key file `{}`: {}",
            tls_cfg.key_path, e
        ))
    })?;
    let mut keys: Vec<rustls::pki_types::PrivateKeyDer<'static>> =
        rustls_pemfile::private_key(&mut Cursor::new(key_pem))
            .map(|opt| opt.into_iter().collect())
            .map_err(|e| {
                crate::NoorError::Internal(format!("TLS: failed to parse key PEM: {}", e))
            })?;

    let private_key = keys.pop().ok_or_else(|| {
        crate::NoorError::Internal("TLS: no private key found in key file".to_string())
    })?;

    // Build the rustls `ServerConfig`. We use `with_no_client_auth`
    // (server-only TLS — client certs are not verified) which is the
    // standard setup for a public web server.
    let mut server_config = rustls::server::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(cert_chain, private_key)
        .map_err(|e| {
            crate::NoorError::Internal(format!("TLS: failed to build server config: {}", e))
        })?;

    // Configure ALPN protocols. When h2 is enabled, advertise both
    // "h2" and "http/1.1" so the client can pick. Otherwise just
    // advertise "http/1.1".
    if tls_cfg.enable_http2 {
        server_config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    } else {
        server_config.alpn_protocols = vec![b"http/1.1".to_vec()];
    }

    Ok(tokio_rustls::TlsAcceptor::from(Arc::new(server_config)))
}

/// Convert a hyper request into a Noor `Request`, dispatch it through the
/// router, and convert the Noor `Response` into a hyper response.
///
/// After the handler runs, applies post-processing middleware based on the
/// application config:
/// - CORS headers (if `security.cors_origins` is non-empty)
/// - Security headers (X-Content-Type-Options, X-Frame-Options, etc.)
/// - Request logging (via `tracing`)
async fn handle_request(
    req: HyperRequest<Incoming>,
    router: Arc<Router>,
    config: Arc<Config>,
    peer_ip: Option<String>,
    ws_server: Option<Arc<crate::core::websocket::WebSocketServer>>,
) -> Result<HyperResponse<Full<Bytes>>, Infallible> {
    let start = std::time::Instant::now();
    let method_str = req.method().as_str().to_string();
    let uri_str = req.uri().to_string();

    // --- Map hyper request → Noor request ---
    let method = Method::from_str(req.method().as_str()).unwrap_or(Method::Get);

    // Collect headers (case-insensitive lookups later via `header()`).
    let mut headers = std::collections::HashMap::new();
    for (name, value) in req.headers().iter() {
        if let Ok(v) = value.to_str() {
            headers.insert(name.as_str().to_string(), v.to_string());
        }
    }

    // --- WebSocket upgrade detection ---
    // Check BEFORE consuming the body, because `hyper::upgrade::on(req)`
    // needs ownership of the entire request (not just the body).
    let is_ws_upgrade = crate::core::websocket::is_upgrade_request(&headers);
    if is_ws_upgrade {
        // Build the 101 Switching Protocols response with the
        // `Sec-WebSocket-Accept` header.
        if let Some(ws_resp) = crate::core::websocket::handshake_response(&headers) {
            #[cfg(feature = "websocket-upgrade")]
            {
                if let Some(ws_srv) = &ws_server {
                    // Spawn a task to handle the upgraded WebSocket
                    // connection. The 101 response is returned
                    // immediately; hyper sees the `Upgrade` header and
                    // gives us the raw connection via `upgrade::on`.
                    let ws_srv = ws_srv.clone();
                    tokio::task::spawn(async move {
                        match hyper::upgrade::on(req).await {
                            Ok(upgraded) => {
                                let io = TokioIo::new(upgraded);
                                // `from_raw_socket` starts framing
                                // (the handshake is already done via
                                // our 101 response).
                                let ws_stream = tokio_tungstenite::WebSocketStream::from_raw_socket(
                                    io,
                                    tokio_tungstenite::tungstenite::protocol::Role::Server,
                                    None,
                                ).await;

                                // Create a framework `Connection` and
                                // register it on the `WebSocketServer`.
                                let conn_id = uuid::Uuid::new_v4().to_string();
                                let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
                                let conn = crate::core::websocket::Connection::new(
                                    conn_id.clone(),
                                    tx,
                                );
                                ws_srv.add_connection(conn);

                                tracing::info!(
                                    connection_id = %conn_id,
                                    "WebSocket connection established"
                                );

                                // Split the WebSocket into sink + stream.
                                use futures::StreamExt;
                                use futures::SinkExt;
                                let (mut ws_sink, mut ws_source) = ws_stream.split();

                                // --- Write pump: channel → WebSocket ---
                                // Reads JSON strings from the
                                // `Connection.sender` channel and
                                // sends them as WebSocket text
                                // messages. When the channel is
                                // closed (connection removed from
                                // server), the pump exits.
                                let ws_srv_write = ws_srv.clone();
                                let conn_id_write = conn_id.clone();
                                let write_task = tokio::task::spawn(async move {
                                    while let Some(json) = rx.recv().await {
                                        if ws_sink
                                            .send(tokio_tungstenite::tungstenite::Message::Text(json))
                                            .await
                                            .is_err()
                                        {
                                            break;
                                        }
                                    }
                                    // Channel closed — remove connection.
                                    ws_srv_write.remove_connection(&conn_id_write);
                                });

                                // --- Read pump: WebSocket → framework ---
                                // Reads WebSocket messages, parses
                                // text frames as `WsMessage`, and
                                // dispatches them via the server's
                                // broadcast mechanism.
                                let ws_srv_read = ws_srv.clone();
                                let conn_id_read = conn_id.clone();
                                let read_task = tokio::task::spawn(async move {
                                    use tokio_tungstenite::tungstenite::Message;
                                    while let Some(msg_result) = ws_source.next().await {
                                        match msg_result {
                                            Ok(Message::Text(text)) => {
                                                // Try to parse as a
                                                // `WsMessage`. If it
                                                // parses, broadcast to
                                                // the message's channel
                                                // (if any). If not,
                                                // broadcast as a raw
                                                // "message" event.
                                                if let Ok(ws_msg) =
                                                    crate::core::websocket::WsMessage::from_json(&text)
                                                {
                                                    if let Some(ref ch) = ws_msg.channel {
                                                        ws_srv_read
                                                            .broadcast_to_channel(ch, &ws_msg);
                                                    } else {
                                                        ws_srv_read.broadcast(&ws_msg);
                                                    }
                                                }
                                            }
                                            Ok(Message::Binary(data)) => {
                                                tracing::debug!(
                                                    connection_id = %conn_id_read,
                                                    len = data.len(),
                                                    "WebSocket binary frame received"
                                                );
                                            }
                                            Ok(Message::Ping(payload)) => {
                                                // Respond with pong
                                                // automatically (tungstenite
                                                // usually does this, but
                                                // being explicit doesn't
                                                // hurt).
                                                let _ = payload;
                                            }
                                            Ok(Message::Close(_)) => {
                                                tracing::info!(
                                                    connection_id = %conn_id_read,
                                                    "WebSocket connection closed by client"
                                                );
                                                ws_srv_read.remove_connection(&conn_id_read);
                                                break;
                                            }
                                            _ => {}
                                        }
                                    }
                                });

                                    // Wait for either pump to finish
                                    // (both will exit when the
                                    // connection closes).
                                    let _ = write_task.await;
                                    let _ = read_task.await;
                            }
                            Err(e) => {
                                tracing::error!(
                                    error = %e,
                                    "WebSocket upgrade failed: could not get upgraded connection"
                                );
                            }
                        }
                    });

                    return Ok(to_hyper_response(ws_resp));
                }
            }

            // No ws_server attached (or feature disabled) — tell the
            // client we can't upgrade.
            return Ok(to_hyper_response(
                Response::new(StatusCode(426))
                    .text("WebSocket upgrade required but no WebSocket server attached. \
                           Use Server::with_websocket() and enable the `websocket-upgrade` feature."),
            ));
        }
    }

    let user_agent = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("user-agent"))
        .map(|(_, v)| v.clone());
    // Prefer X-Forwarded-For (set by reverse proxies); fall back to the
    // TCP peer address.
    let client_ip = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("x-forwarded-for"))
        .map(|(_, v)| v.split(',').next().unwrap_or("").trim().to_string())
        .or(peer_ip);

    // Collect the full body, enforcing the configured body size limit.
    let body_limit = config.server.body_limit;
    let body_bytes = match req.into_body().collect().await {
        Ok(collected) => {
            let bytes = collected.to_bytes();
            if bytes.len() > body_limit {
                // Body too large — return 413 immediately.
                let resp = Response::new(StatusCode::PAYLOAD_TOO_LARGE)
                    .text(format!(
                        "Body size {} exceeds limit of {} bytes",
                        bytes.len(),
                        body_limit
                    ));
                return Ok(to_hyper_response(resp));
            }
            bytes
        }
        Err(_) => Bytes::new(),
    };

    let mut request = Request::new(method, uri_str.clone());
    request.headers = headers;
    request.body = body_bytes;
    request.user_agent = user_agent;
    request.client_ip = client_ip;
    request.is_secure = false; // would need TLS info to set this
    request.parse_cookies(); // populate request.cookies from Cookie header

    // --- Dispatch ---
    let mut response: Response = match router.dispatch(request) {
        Ok(resp) => resp,
        Err(e) => {
            let code = e.status_code();
            let status_code = match code {
                400 => StatusCode::BAD_REQUEST,
                401 => StatusCode::UNAUTHORIZED,
                403 => StatusCode::FORBIDDEN,
                404 => StatusCode::NOT_FOUND,
                405 => StatusCode::METHOD_NOT_ALLOWED,
                429 => StatusCode::TOO_MANY_REQUESTS,
                500 => StatusCode::INTERNAL_SERVER_ERROR,
                502 => StatusCode::BAD_GATEWAY,
                503 => StatusCode::SERVICE_UNAVAILABLE,
                _ => StatusCode::INTERNAL_SERVER_ERROR,
            };
            let body = format!("Internal Server Error: {}", e);
            Response::new(status_code).text(body)
        }
    };

    // --- Post-processing: CORS headers ---
    if !config.security.cors_origins.is_empty() {
        let cors = crate::core::middleware::cors::CorsMiddleware::new(
            crate::core::middleware::cors::CorsConfig {
                allowed_origins: config.security.cors_origins.clone(),
                ..Default::default()
            },
        );
        // We need a lightweight Request for `apply_headers`; reconstruct
        // just the method (the only field CORS uses).
        let dummy_req = Request::new(method, uri_str.clone());
        cors.apply_headers(&dummy_req, &mut response);
    }

    // --- Post-processing: security headers (Helmet) ---
    // use the real HelmetMiddleware (CSP, Permissions-Policy, COOP,
    // COEP, CORP, X-DNS-Prefetch-Control, etc.) instead of the older
    // 5-header `apply_security_headers` shim.
    if config.security.secure_headers {
        crate::core::middleware::helmet::HelmetMiddleware::new()
            .apply(&mut response);
    }

    // --- Post-processing: response compression ---
    // Compress the response body if:
    //   - compression is enabled in config
    //   - the body is large enough (>= min_size)
    //   - the content type is compressible
    //   - the client sent Accept-Encoding
    if config.server.compression {
        let comp_config = crate::core::brotli::CompressionConfig::default();
        // Reconstruct a lightweight Request for compress_response (it only
        // reads the Accept-Encoding header).
        let dummy_req = Request::new(method, uri_str.clone());
        crate::core::brotli::compress_response(&dummy_req, &mut response, &comp_config);
    }

    // --- Request logging ---
    let elapsed = start.elapsed();
    tracing::info!(
        method = %method_str,
        path = %uri_str,
        status = response.status.0,
        elapsed_ms = elapsed.as_millis() as u64,
        "request"
    );

    // --- Map Noor response → hyper response ---
    Ok(to_hyper_response(response))
}

/// Apply standard security hardening headers to a response.
///
/// **Deprecated:** Prefer `crate::core::middleware::helmet::HelmetMiddleware`,
/// which is now wired into the request pipeline (P0 fix) and applies a
/// richer set of headers (CSP, Permissions-Policy, COOP, COEP, CORP, etc.)
/// on top of the ones here. This function is kept for callers that build
/// responses outside the server pipeline (e.g. in tests) and only need
/// the legacy 5-header baseline.
#[deprecated(note = "Use HelmetMiddleware instead; wired into server pipeline")]
#[allow(dead_code)]
fn apply_security_headers(response: &mut Response) {
    response
        .headers
        .entry("x-content-type-options".to_string())
        .or_insert_with(|| "nosniff".to_string());
    response
        .headers
        .entry("x-frame-options".to_string())
        .or_insert_with(|| "DENY".to_string());
    response
        .headers
        .entry("x-xss-protection".to_string())
        .or_insert_with(|| "1; mode=block".to_string());
    response
        .headers
        .entry("strict-transport-security".to_string())
        .or_insert_with(|| "max-age=31536000; includeSubDomains".to_string());
    response
        .headers
        .entry("referrer-policy".to_string())
        .or_insert_with(|| "strict-origin-when-cross-origin".to_string());
}

/// Convert a Noor `Response` into a hyper `Response<Full<Bytes>>`.
fn to_hyper_response(resp: Response) -> HyperResponse<Full<Bytes>> {
    let status = hyper::StatusCode::from_u16(resp.status.0).unwrap_or(hyper::StatusCode::OK);

    // Capture the body length before moving the bytes into `Full`.
    let body_len = resp.body.len();
    let mut builder = HyperResponse::builder().status(status);

    for (name, value) in &resp.headers {
        if let Ok(header_name) = hyper::header::HeaderName::from_bytes(name.as_bytes()) {
            if let Ok(header_value) = hyper::header::HeaderValue::from_str(value) {
                builder = builder.header(header_name, header_value);
            }
        }
    }

    // Always set Content-Length to the actual body length (overriding any
    // stale value the handler may have set).
    builder = builder.header(hyper::header::CONTENT_LENGTH, body_len.to_string());

    let body = Full::new(resp.body);
    builder.body(body).unwrap_or_else(|_| {
        HyperResponse::builder()
            .status(500)
            .body(Full::new(Bytes::from_static(b"Internal Server Error")))
            .expect("static fallback response")
    })
}

/// Fallback for the number of CPUs when the configured worker count is 0.
fn num_cpus_fallback() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
}
