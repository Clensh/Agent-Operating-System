//! Browser credentials arrive over the SSH connection, never in the HTTP URL.
//! The SSH-only account signs a 60-second grant. Exchanging it yields a session
//! for this tab. The same key survives live upgrades without a server-side login DB.
use super::App;
use crate::system::now;
use axum::{
    body::Bytes,
    extract::{Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode as Code, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as BASE64};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use uuid::Uuid;

const ORIGIN: &str = "http://127.0.0.1:4710";
const SESSION: u64 = 86400;
const CSP: &str = "default-src 'self'; connect-src 'self' ws://127.0.0.1:4710; script-src 'self'; img-src 'self' data: blob:; style-src 'self' 'unsafe-inline'; object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'";

pub struct Auth {
    mac: Hmac<Sha256>,
}

impl Auth {
    pub fn new(key: Vec<u8>) -> anyhow::Result<Self> {
        anyhow::ensure!(key.len() >= 32, "console credential too short");
        let mac = Hmac::<Sha256>::new_from_slice(&key).expect("HMAC accepts any key size");
        Ok(Self { mac })
    }

    fn mac(&self, message: &str) -> Hmac<Sha256> {
        let mut h = self.mac.clone();
        h.update(message.as_bytes());
        h
    }

    pub fn issue(&self, kind: &str, ttl: u64) -> String {
        let body = format!("{kind}.{}.{}", now() + ttl, Uuid::new_v4().simple());
        let sig = BASE64.encode(self.mac(&body).finalize().into_bytes());
        format!("{body}.{sig}")
    }

    fn verify(&self, token: &str, kind: &str, ttl: u64) -> Option<u64> {
        let (body, sig) = token.rsplit_once('.')?;
        let mut parts = body.split('.');
        if parts.next()? != kind || token.len() > 160 {
            return None;
        }
        let exp: u64 = parts.next()?.parse().ok()?;
        let t = now();
        if t >= exp || exp > t + ttl || parts.next()?.len() != 32 || parts.next().is_some() {
            return None;
        }
        self.mac(body)
            .verify_slice(&BASE64.decode(sig).ok()?)
            .ok()?;
        Some(exp)
    }
}

impl App {
    pub(super) async fn consume(&self, token: &str, kind: &str, ttl: u64) -> bool {
        let Some(exp) = self.auth.verify(token, kind, ttl) else {
            return false;
        };
        let digest = Sha256::digest(token.as_bytes()).into();
        self.database(move |db| db.consume_grant(digest, exp))
            .await
            .unwrap_or(false)
    }
}

pub(super) fn bearer(headers: &HeaderMap) -> &str {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "))
        .unwrap_or_default()
}

// Read the bounded body before spending a grant. Older SSH clients send
// an empty JSON object in a second write after the request headers.
pub async fn exchange(State(app): State<App>, headers: HeaderMap, _: Bytes) -> Response {
    if !app.consume(bearer(&headers), "grant", 60).await {
        return Code::UNAUTHORIZED.into_response();
    }
    // Let clients explain a paused queue before asking for a CI plan.
    // Admission still rechecks the live mode and drain under the queue lock.
    axum::Json(serde_json::json!({
        "key": app.auth.issue("session", SESSION),
        "roles": app.paths.mode(),
        "drain": app.paths.draining(),
    }))
    .into_response()
}

pub async fn authenticated(State(app): State<App>, mut req: Request, next: Next) -> Response {
    let Some(exp) = app.auth.verify(bearer(req.headers()), "session", SESSION) else {
        return Code::UNAUTHORIZED.into_response();
    };
    req.extensions_mut().insert(Expiry(exp));
    next.run(req).await
}

#[derive(Clone, Copy)]
pub struct Expiry(pub u64);

fn static_asset(path: &str) -> bool {
    path == "/wallpaper.svg"
        || path.starts_with("/novnc/")
        || (!path.starts_with("/api/")
            && path != "/health"
            && path != "/"
            && !path.ends_with(".html")
            && matches!(
                path.rsplit_once('.').map(|(_, ext)| ext),
                Some("js" | "mjs" | "css" | "svg" | "woff2" | "png" | "ico")
            ))
}

fn asset_etag() -> &'static HeaderValue {
    static ETAG: std::sync::OnceLock<HeaderValue> = std::sync::OnceLock::new();
    ETAG.get_or_init(|| {
        HeaderValue::from_str(&format!("\"v{}\"", crate::VERSION)).expect("valid version etag")
    })
}

pub async fn perimeter(req: Request, next: Next) -> Response {
    let headers = req.headers();
    let origin = headers.get(header::ORIGIN);
    if !headers
        .get(header::HOST)
        .is_some_and(|h| h == "127.0.0.1:4710")
        || origin.is_some_and(|h| h != ORIGIN)
        || ((req.method() == Method::POST || headers.contains_key(header::UPGRADE))
            && origin.is_none())
        || headers
            .get("sec-fetch-site")
            .is_some_and(|h| h != "same-origin" && h != "none")
    {
        return Code::FORBIDDEN.into_response();
    }
    let cacheable = (req.method() == Method::GET || req.method() == Method::HEAD)
        && static_asset(req.uri().path());
    let etag = asset_etag();
    let matched_etag = cacheable
        && headers
            .get(header::IF_NONE_MATCH)
            .is_some_and(|value| value == etag);
    let mut res = next.run(req).await;
    if matched_etag && res.status() == Code::OK {
        res = Code::NOT_MODIFIED.into_response();
    }
    let cache_control =
        if cacheable && (res.status().is_success() || res.status() == Code::NOT_MODIFIED) {
            res.headers_mut().insert(header::ETAG, etag.clone());
            "private, no-cache"
        } else {
            "no-store"
        };
    for (name, value) in [
        ("cache-control", cache_control),
        ("content-security-policy", CSP),
        ("x-frame-options", "DENY"),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        ("cross-origin-resource-policy", "same-origin"),
        (
            "permissions-policy",
            "camera=(), microphone=(), geolocation=()",
        ),
    ] {
        res.headers_mut()
            .insert(name, HeaderValue::from_static(value));
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restricts_a_grant_to_its_purpose_issuer_and_lifetime() {
        let a = Auth::new(vec![8; 32]).unwrap();
        let other = Auth::new(vec![7; 32]).unwrap();
        let t = a.issue("grant", 60);
        assert!(other.verify(&t, "grant", 60).is_none());
        assert!(a.verify(&t, "session", SESSION).is_none());
        assert!(
            a.verify(&t.replace("grant", "session"), "session", SESSION)
                .is_none()
        );
        assert!(a.verify(&a.issue("grant", 0), "grant", 60).is_none());
        assert!(a.verify(&t, "grant", 60).is_some());
    }
}
