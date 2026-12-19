use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use http_body_util::BodyExt;
use serde_json::Value;
use text_converter::server::{DEFAULT_HOST, DEFAULT_PORT, ServerConfig, build_router};
use tower::ServiceExt;

#[tokio::test]
async fn health_endpoint_returns_ok_and_security_headers() {
    let config = ServerConfig::default();
    assert_eq!(config.host, DEFAULT_HOST);
    assert_eq!(config.port, DEFAULT_PORT);

    let app = build_router(&config);
    let response = app
        .oneshot(
            Request::builder()
                .uri("/api/health")
                .body(Body::empty())
                .expect("static request"),
        )
        .await
        .expect("router response");

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers().get(header::X_CONTENT_TYPE_OPTIONS),
        Some(&header::HeaderValue::from_static("nosniff"))
    );
    assert_eq!(
        response.headers().get(header::REFERRER_POLICY),
        Some(&header::HeaderValue::from_static("no-referrer"))
    );
    assert!(response.headers().contains_key(header::CONTENT_SECURITY_POLICY));

    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("collect body")
        .to_bytes();
    let payload: Value = serde_json::from_slice(&bytes).expect("valid JSON");
    assert_eq!(payload["status"], "ok");
    assert_eq!(payload["service"], "text-converter");
}

