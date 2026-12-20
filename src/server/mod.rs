pub mod convert;
pub mod pdf_forms;

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::{
    Json, Router,
    extract::DefaultBodyLimit,
    http::{HeaderValue, Request, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use axum_server::tls_rustls::RustlsConfig;
use serde::Serialize;
use tokio::net::TcpListener;
use tower_http::trace::TraceLayer;
use tracing::{info, warn};

use crate::error::AppError;
use crate::pdf_forms::templates::TemplateStore;
use crate::pipeline::FormatRegistry;

/// Default loopback bind address (`127.0.0.1:7878`).
pub const DEFAULT_HOST: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
pub const DEFAULT_PORT: u16 = 7878;

/// Default maximum multipart upload body size (32 MiB).
pub const DEFAULT_MAX_UPLOAD_BYTES: usize = 32 * 1024 * 1024;

// Embedded static UI assets so the release binary works standalone from any directory.
const INDEX_HTML: &str = include_str!("../../static/index.html");
const TOKENS_CSS: &str = include_str!("../../static/tokens.css");
const STYLES_CSS: &str = include_str!("../../static/styles.css");
const APP_JS: &str = include_str!("../../static/app.js");
const COORDS_JS: &str = include_str!("../../static/coords.js");
const PASTE_MD_JS: &str = include_str!("../../static/paste_md.js");

// Embedded brand & browser favicon assets from `.icons/`.
const FAVICON_ICO: &[u8] = include_bytes!("../../.icons/favicon.ico");
const FAVICON_16_PNG: &[u8] = include_bytes!("../../.icons/favicon-16x16.png");
const FAVICON_32_PNG: &[u8] = include_bytes!("../../.icons/favicon-32x32.png");
const APPLE_TOUCH_ICON_PNG: &[u8] = include_bytes!("../../.icons/apple-touch-icon.png");
const BRAND_ICON_PNG: &[u8] = include_bytes!("../../.icons/logo-buena-carajo-icono.png");

/// Shared immutable application state injected into Axum handlers.
pub struct AppState {
    pub registry: Arc<FormatRegistry>,
    pub templates: TemplateStore,
    pub max_upload_bytes: usize,
}

/// Runtime configuration for the localhost HTTP/HTTPS server.
#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub host: IpAddr,
    pub port: u16,
    pub max_upload_bytes: usize,
    pub templates_dir: PathBuf,
    pub tls_cert_path: Option<PathBuf>,
    pub tls_key_path: Option<PathBuf>,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            host: DEFAULT_HOST,
            port: DEFAULT_PORT,
            max_upload_bytes: DEFAULT_MAX_UPLOAD_BYTES,
            templates_dir: TemplateStore::default_dir(),
            tls_cert_path: None,
            tls_key_path: None,
        }
    }
}

impl ServerConfig {
    /// Loads server configuration from `HOST`, `PORT`, `MAX_UPLOAD_BYTES`, `FORM_TEMPLATES_DIR`,
    /// and optional `TLS_CERT_PATH` / `TLS_KEY_PATH`.
    /// Defaults strictly to `127.0.0.1:7878`.
    pub fn from_env() -> Result<Self, AppError> {
        let host = match std::env::var("HOST") {
            Ok(raw) if !raw.trim().is_empty() => raw
                .trim()
                .parse::<IpAddr>()
                .map_err(|_| AppError::BadRequest(format!("invalid HOST address: {raw}")))?,
            _ => DEFAULT_HOST,
        };

        let port = match std::env::var("PORT") {
            Ok(raw) if !raw.trim().is_empty() => raw
                .trim()
                .parse::<u16>()
                .map_err(|_| AppError::BadRequest(format!("invalid PORT value: {raw}")))?,
            _ => DEFAULT_PORT,
        };

        let max_upload_bytes = match std::env::var("MAX_UPLOAD_BYTES") {
            Ok(raw) if !raw.trim().is_empty() => raw
                .trim()
                .parse::<usize>()
                .map_err(|_| AppError::BadRequest(format!("invalid MAX_UPLOAD_BYTES: {raw}")))?,
            _ => DEFAULT_MAX_UPLOAD_BYTES,
        };

        let tls_cert_path = non_empty_env_path("TLS_CERT_PATH");
        let tls_key_path = non_empty_env_path("TLS_KEY_PATH");
        if tls_cert_path.is_some() != tls_key_path.is_some() {
            return Err(AppError::BadRequest(
                "both TLS_CERT_PATH and TLS_KEY_PATH must be set to enable HTTPS".to_string(),
            ));
        }

        if !host.is_loopback() {
            warn!(%host, "server configured to bind non-loopback address explicitly");
        }

        Ok(Self {
            host,
            port,
            max_upload_bytes,
            templates_dir: TemplateStore::default_dir(),
            tls_cert_path,
            tls_key_path,
        })
    }

    pub fn socket_addr(&self) -> SocketAddr {
        SocketAddr::new(self.host, self.port)
    }
}

fn non_empty_env_path(key: &str) -> Option<PathBuf> {
    std::env::var(key)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

#[derive(Debug, Serialize)]
struct HealthResponse {
    status: &'static str,
    service: &'static str,
    version: &'static str,
}

async fn health_handler() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok",
        service: env!("CARGO_PKG_NAME"),
        version: env!("CARGO_PKG_VERSION"),
    })
}

fn static_response(body: &'static str, content_type: &'static str) -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, HeaderValue::from_static(content_type))],
        body,
    )
        .into_response()
}

fn static_bytes_response(body: &'static [u8], content_type: &'static str) -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, HeaderValue::from_static(content_type))],
        body,
    )
        .into_response()
}

/// Attaches hardened security headers to every HTTP response.
async fn security_headers(request: Request<axum::body::Body>, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; img-src 'self' data: blob:; style-src 'self' 'unsafe-inline'; script-src 'self'; object-src 'none'; frame-ancestors 'none'",
        ),
    );
    response
}

/// Builds the Axum application router with security headers, UI routes, and explicit body limits.
pub fn build_router(config: &ServerConfig) -> Router {
    let state = Arc::new(AppState {
        registry: Arc::new(FormatRegistry::new()),
        templates: TemplateStore::new(config.templates_dir.clone()),
        max_upload_bytes: config.max_upload_bytes,
    });

    Router::new()
        .route("/", get(|| async { static_response(INDEX_HTML, "text/html; charset=utf-8") }))
        .route(
            "/static/tokens.css",
            get(|| async { static_response(TOKENS_CSS, "text/css; charset=utf-8") }),
        )
        .route(
            "/static/styles.css",
            get(|| async { static_response(STYLES_CSS, "text/css; charset=utf-8") }),
        )
        .route(
            "/static/app.js",
            get(|| async { static_response(APP_JS, "application/javascript; charset=utf-8") }),
        )
        .route(
            "/static/coords.js",
            get(|| async { static_response(COORDS_JS, "application/javascript; charset=utf-8") }),
        )
        .route(
            "/static/paste_md.js",
            get(|| async { static_response(PASTE_MD_JS, "application/javascript; charset=utf-8") }),
        )
        .route(
            "/favicon.ico",
            get(|| async { static_bytes_response(FAVICON_ICO, "image/x-icon") }),
        )
        .route(
            "/static/icons/favicon-16x16.png",
            get(|| async { static_bytes_response(FAVICON_16_PNG, "image/png") }),
        )
        .route(
            "/static/icons/favicon-32x32.png",
            get(|| async { static_bytes_response(FAVICON_32_PNG, "image/png") }),
        )
        .route(
            "/static/icons/apple-touch-icon.png",
            get(|| async { static_bytes_response(APPLE_TOUCH_ICON_PNG, "image/png") }),
        )
        .route(
            "/static/icons/logo-buena-carajo-icono.png",
            get(|| async { static_bytes_response(BRAND_ICON_PNG, "image/png") }),
        )
        .route("/api/health", get(health_handler))
        .route("/api/formats", get(convert::formats_handler))
        .route("/api/convert", post(convert::convert_handler))
        .route("/api/pdf-forms/inspect", post(pdf_forms::inspect_handler))
        .route("/api/pdf-forms/fill", post(pdf_forms::fill_handler))
        .route(
            "/api/pdf-forms/templates",
            get(pdf_forms::list_templates_handler).post(pdf_forms::save_template_handler),
        )
        .route(
            "/api/pdf-forms/templates/{id}",
            get(pdf_forms::get_template_handler).delete(pdf_forms::delete_template_handler),
        )
        .with_state(state)
        .layer(DefaultBodyLimit::max(config.max_upload_bytes))
        .layer(middleware::from_fn(security_headers))
        .layer(TraceLayer::new_for_http())
}

/// Runs the localhost HTTP (or HTTPS when `TLS_CERT_PATH` and `TLS_KEY_PATH` are set)
/// server until a `SIGINT` or `SIGTERM` shutdown signal arrives.
pub async fn serve(config: ServerConfig) -> Result<(), AppError> {
    let addr = config.socket_addr();
    let app = build_router(&config);

    if let (Some(cert_path), Some(key_path)) = (&config.tls_cert_path, &config.tls_key_path) {
        let tls_config = RustlsConfig::from_pem_file(cert_path, key_path)
            .await
            .map_err(|err| {
                AppError::Internal(format!(
                    "failed loading TLS certificate '{}' / key '{}': {err}",
                    cert_path.display(),
                    key_path.display()
                ))
            })?;

        let handle: axum_server::Handle<SocketAddr> = axum_server::Handle::new();
        let shutdown_handle = handle.clone();
        tokio::spawn(async move {
            shutdown_signal().await;
            shutdown_handle.graceful_shutdown(Some(Duration::from_secs(10)));
        });

        info!("listening on https://{addr}");
        axum_server::bind_rustls(addr, tls_config)
            .handle(handle)
            .serve(app.into_make_service())
            .await
            .map_err(|err| AppError::Internal(format!("HTTPS server error: {err}")))?;

        info!("HTTPS server shut down cleanly");
        return Ok(());
    }

    let listener = TcpListener::bind(addr)
        .await
        .map_err(|err| AppError::Internal(format!("failed to bind {addr}: {err}")))?;

    info!("listening on http://{addr}");

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .map_err(|err| AppError::Internal(format!("server error: {err}")))?;

    info!("server shut down cleanly");
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(err) = tokio::signal::ctrl_c().await {
            warn!("failed to install Ctrl+C signal handler: {err}");
        }
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(err) => {
                warn!("failed to install SIGTERM signal handler: {err}");
                std::future::pending::<()>().await;
            }
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => info!("received SIGINT, starting graceful shutdown"),
        () = terminate => info!("received SIGTERM, starting graceful shutdown"),
    }
}
