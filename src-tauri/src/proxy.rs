use crate::db::Db;
use crate::stream::StreamResolver;
use axum::{
    body::Body,
    extract::{Path, Query, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use serde::Deserialize;
use std::io::SeekFrom;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::net::TcpListener;
use tokio_util::io::ReaderStream;
use url::Url;

#[derive(Clone)]
pub struct ProxyState {
    pub http: reqwest::Client,
    pub stream: Arc<StreamResolver>,
    pub db: Arc<Db>,
}

#[derive(Deserialize)]
pub struct StreamQuery {
    quality: Option<String>,
}

#[derive(Deserialize)]
pub struct ThumbQuery {
    url: String,
}

pub async fn start_proxy_server(state: ProxyState) -> Result<u16, String> {
    let app = Router::new()
        .route("/stream/{video_id}", get(handle_stream))
        .route("/thumb", get(handle_thumb))
        .with_state(state);

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("Failed to bind proxy server: {}", e))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("Failed to read proxy addr: {}", e))?
        .port();

    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    Ok(port)
}

async fn handle_stream(
    State(state): State<ProxyState>,
    Path(video_id): Path<String>,
    Query(query): Query<StreamQuery>,
    headers: HeaderMap,
) -> Response {
    let range_header = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);

    if let Ok(Some(dl)) = state.db.get_download(&video_id) {
        let file_path = std::path::PathBuf::from(&dl.file_path);
        if file_path.is_file() {
            return serve_local_file(&file_path, &dl.mime_type, range_header.as_deref()).await;
        }
    }

    let quality = query.quality.as_deref().unwrap_or("high");
    let resolved = match state.stream.resolve(&video_id, quality).await {
        Ok(r) => r,
        Err(e) => return (StatusCode::BAD_GATEWAY, e).into_response(),
    };

    let mut upstream_resp = fetch_upstream(&state.http, &resolved.url, &resolved.user_agent, range_header.as_deref()).await;
    if let Ok(ref resp) = upstream_resp {
        let code = resp.status().as_u16();
        if code == 403 || code == 410 {
            state.stream.invalidate_and_mark_failed(&video_id, &resolved.client_key);
            if let Ok(retried) = state.stream.resolve(&video_id, quality).await {
                upstream_resp = fetch_upstream(&state.http, &retried.url, &retried.user_agent, range_header.as_deref()).await;
            }
        }
    }

    match upstream_resp {
        Ok(resp) => {
            let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::OK);
            let mut builder = Response::builder()
                .status(status)
                .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                .header(header::ACCEPT_RANGES, "bytes");

            if let Some(ct) = resp.headers().get(header::CONTENT_TYPE) {
                builder = builder.header(header::CONTENT_TYPE, ct);
            } else {
                builder = builder.header(header::CONTENT_TYPE, resolved.mime_type);
            }
            if let Some(cl) = resp.headers().get(header::CONTENT_LENGTH) {
                builder = builder.header(header::CONTENT_LENGTH, cl);
            }
            if let Some(cr) = resp.headers().get(header::CONTENT_RANGE) {
                builder = builder.header(header::CONTENT_RANGE, cr);
            }

            let stream = resp.bytes_stream();
            builder
                .body(Body::from_stream(stream))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
        }
        Err(e) => (StatusCode::BAD_GATEWAY, e).into_response(),
    }
}

async fn fetch_upstream(
    http: &reqwest::Client,
    url: &str,
    user_agent: &str,
    range: Option<&str>,
) -> Result<reqwest::Response, String> {
    let mut req = http.get(url).header("User-Agent", user_agent);
    if let Some(r) = range {
        req = req.header(header::RANGE, r);
    }
    req.send()
        .await
        .map_err(|e| format!("Upstream stream fetch failed: {}", e))
}

async fn serve_local_file(
    path: &std::path::Path,
    mime_type: &str,
    range: Option<&str>,
) -> Response {
    let mut file = match tokio::fs::File::open(path).await {
        Ok(f) => f,
        Err(e) => return (StatusCode::NOT_FOUND, e.to_string()).into_response(),
    };
    let total = match file.metadata().await {
        Ok(m) => m.len(),
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };

    let (start, end, is_partial) = match parse_range(range, total) {
        Some((s, e)) => (s, e, true),
        None => (0, total.saturating_sub(1), false),
    };

    if start >= total && total > 0 {
        return Response::builder()
            .status(StatusCode::RANGE_NOT_SATISFIABLE)
            .header(header::CONTENT_RANGE, format!("bytes */{}", total))
            .body(Body::empty())
            .unwrap_or_else(|_| StatusCode::RANGE_NOT_SATISFIABLE.into_response());
    }

    if file.seek(SeekFrom::Start(start)).await.is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let len = if total == 0 { 0 } else { end - start + 1 };
    let limited = file.take(len);
    let stream = ReaderStream::new(limited);

    let mut builder = Response::builder()
        .status(if is_partial {
            StatusCode::PARTIAL_CONTENT
        } else {
            StatusCode::OK
        })
        .header(header::CONTENT_TYPE, mime_type)
        .header(header::CONTENT_LENGTH, len.to_string())
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*");

    if is_partial {
        builder = builder.header(
            header::CONTENT_RANGE,
            format!("bytes {}-{}/{}", start, end, total),
        );
    }

    builder
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn parse_range(range: Option<&str>, total: u64) -> Option<(u64, u64)> {
    let r = range?.strip_prefix("bytes=")?;
    let (s_str, e_str) = r.split_once('-')?;
    let start: u64 = s_str.trim().parse().ok()?;
    let end: u64 = if e_str.trim().is_empty() {
        total.saturating_sub(1)
    } else {
        e_str.trim().parse::<u64>().ok()?.min(total.saturating_sub(1))
    };
    if start > end {
        return None;
    }
    Some((start, end))
}

async fn handle_thumb(
    State(state): State<ProxyState>,
    Query(query): Query<ThumbQuery>,
) -> Response {
    let Ok(parsed) = Url::parse(&query.url) else {
        return (StatusCode::BAD_REQUEST, "Invalid image URL").into_response();
    };
    if parsed.scheme() != "https" {
        return (StatusCode::BAD_REQUEST, "HTTPS required").into_response();
    }
    let host = parsed.host_str().unwrap_or("");
    let allowed = ["googleusercontent.com", "ytimg.com", "ggpht.com", "youtube.com"]
        .iter()
        .any(|suffix| host == *suffix || host.ends_with(&format!(".{}", suffix)));
    if !allowed {
        return (StatusCode::FORBIDDEN, "Host not allowed").into_response();
    }

    let resp = match state.http.get(parsed).send().await {
        Ok(r) => r,
        Err(e) => return (StatusCode::BAD_GATEWAY, e.to_string()).into_response(),
    };
    if !resp.status().is_success() {
        return StatusCode::BAD_GATEWAY.into_response();
    }
    let content_type = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .cloned()
        .unwrap_or_else(|| HeaderValue::from_static("image/jpeg"));
    let bytes = match resp.bytes().await {
        Ok(b) => b,
        Err(e) => return (StatusCode::BAD_GATEWAY, e.to_string()).into_response(),
    };

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(header::CACHE_CONTROL, "public, max-age=86400")
        .body(Body::from(bytes))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}
