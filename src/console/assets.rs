//! Only small, successful static responses can be reused by this browser.
//! The live web tree and noVNC may change independently of the daemon version.
use axum::{
    body::{Body, to_bytes},
    extract::Request,
    http::{HeaderValue, Method, StatusCode as Code, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as BASE64};
use sha2::{Digest, Sha256};

const LIMIT: usize = 256 * 1024;

fn eligible(req: &Request) -> bool {
    let path = req.uri().path();
    req.method() == Method::GET
        && !path.starts_with("/api/")
        && !req.headers().contains_key(header::RANGE)
        && matches!(
            path.rsplit_once('.').map(|(_, ext)| ext),
            Some("js" | "mjs" | "css" | "svg" | "woff2" | "png" | "ico")
        )
}

fn matches(value: &HeaderValue, tag: &str) -> bool {
    value.to_str().is_ok_and(|list| {
        list.split(',')
            .map(str::trim)
            .any(|s| s == "*" || s.strip_prefix("W/").unwrap_or(s) == tag)
    })
}

pub(super) async fn serve(mut req: Request, next: Next) -> (Response, &'static str) {
    const PRIVATE: &str = "no-store";
    if !eligible(&req) {
        return (next.run(req).await, PRIVATE);
    }
    // ServeDir uses second-resolution timestamps. On a quick rollback, even
    // the length and timestamp together may still match the old file.
    req.headers_mut().remove(header::IF_MODIFIED_SINCE);
    let validator = req.headers_mut().remove(header::IF_NONE_MATCH);
    let res = next.run(req).await;
    if res.status() != Code::OK
        || !res
            .headers()
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok()?.parse::<usize>().ok())
            .is_some_and(|len| len <= LIMIT)
    {
        return (res, PRIVATE);
    }
    let (parts, body) = res.into_parts();
    let Ok(data) = to_bytes(body, LIMIT).await else {
        return (Code::INTERNAL_SERVER_ERROR.into_response(), PRIVATE);
    };
    let tag = format!("\"{}\"", BASE64.encode(Sha256::digest(&data)));
    let mut res = if validator.is_some_and(|value| matches(&value, &tag)) {
        Code::NOT_MODIFIED.into_response()
    } else {
        Response::from_parts(parts, Body::from(data))
    };
    res.headers_mut().insert(
        header::ETAG,
        HeaderValue::from_str(&tag).expect("base64 tag"),
    );
    (res, "private, no-cache")
}
