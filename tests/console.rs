use agent_os::{
    console,
    system::{Paths, now},
};
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as BASE64};
use hmac::{Hmac, Mac};
use serde_json::{Value, json};
use sha2::Sha256;
use tower::ServiceExt;

fn grant(key: &[u8]) -> String {
    let body = format!("grant.{}.{}", now() + 55, "a".repeat(32));
    let mut mac = Hmac::<Sha256>::new_from_slice(key).unwrap();
    mac.update(body.as_bytes());
    format!("{body}.{}", BASE64.encode(mac.finalize().into_bytes()))
}

async fn call(
    app: &Router,
    method: &str,
    path: &str,
    key: &str,
    origin: &str,
    body: Value,
) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header("Host", "127.0.0.1:4710")
        .header("Origin", origin)
        .header("Content-Type", "application/json")
        .header("Authorization", format!("Bearer {key}"))
        .body(Body::from(body.to_string()))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let code = response.status();
    let data = to_bytes(response.into_body(), 65536).await.unwrap();
    (code, serde_json::from_slice(&data).unwrap_or_default())
}

fn paths(p: &std::path::Path) -> Paths {
    let p = p.to_path_buf();
    Paths {
        home: p.clone(),
        run: p.clone(),
        data: p.clone(),
        config: p.clone(),
        projects: p.clone(),
    }
}

fn fixture(p: &std::path::Path) -> (Router, String) {
    let key = vec![42; 48];
    let grant = grant(&key);
    let app = console::router(paths(p), key, p.to_owned()).unwrap();
    (app, grant)
}

#[test]
fn package_versions_are_on_demand_and_match_the_active_release() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(dir.path());
    std::fs::write(dir.path().join("update.json"), br#"{"sequence":88}"#).unwrap();
    let catalog = dir.path().join("development.json");
    for (sequence, expected) in [(87, Value::Null), (88, json!("3.4"))] {
        std::fs::write(
            &catalog,
            json!({"sequence":sequence,"versions":{"tmux":"3.4"}}).to_string(),
        )
        .unwrap();
        assert!(paths.update_status().unwrap()["packages"].is_null());
        assert_eq!(
            paths.update_details().unwrap()["packages"]["versions"]["tmux"],
            expected
        );
    }
}

#[tokio::test]
async fn live_logs_are_private_job_scoped_and_unavailable_after_cleanup() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let (app, grant) = fixture(root);
    let id = uuid::Uuid::new_v4().to_string();
    let path = format!("/api/jobs/{id}/log");
    let file = root.join("pipeline-log.json");
    let origin = "http://127.0.0.1:4710";
    let tail = json!({"id":id,"revision":3,"text":"fixture output"});
    std::fs::write(&file, tail.to_string()).unwrap();
    let fetch = |path, key| call(&app, "GET", path, key, origin, Value::Null);
    assert_eq!(fetch(&path, &grant).await.0, StatusCode::UNAUTHORIZED);
    let (_, session) = call(&app, "POST", "/api/claim", &grant, origin, json!({})).await;
    let key = session["key"].as_str().unwrap();
    assert_eq!(fetch(&path, key).await, (StatusCode::OK, tail.clone()));
    let stale = format!("/api/jobs/{}/log", uuid::Uuid::new_v4());
    assert_eq!(fetch(&stale, key).await.1, Value::Null);
    // Valid JSON with trailing whitespace tests the byte limit independently
    // of syntax. A reader must never serve just a valid prefix.
    let mut bytes = tail.to_string().into_bytes();
    bytes.resize(64 * 1024, b' ');
    std::fs::write(&file, &bytes).unwrap();
    assert_eq!(fetch(&path, key).await.1, tail);
    bytes.push(b' ');
    std::fs::write(&file, bytes).unwrap();
    assert_eq!(fetch(&path, key).await.1, Value::Null);
    std::fs::remove_file(&file).unwrap();
    assert_eq!(fetch(&path, key).await.1, Value::Null);
    let target = root.join("unrelated");
    std::fs::write(&target, tail.to_string()).unwrap();
    std::os::unix::fs::symlink(target, file).unwrap();
    assert_eq!(fetch(&path, key).await.1, Value::Null);
}

#[tokio::test]
async fn submission_sends_a_wakeup_after_the_committed_job_is_visible() {
    use tokio::{
        net::UnixDatagram,
        time::{Duration, timeout},
    };
    let root = tempfile::tempdir().unwrap();
    let p = root.path();
    std::fs::create_dir(p.join("demo")).unwrap();
    let (app, grant) = fixture(p);
    let queue = agent_os::jobs::Store::open(&p.join("jobs.db")).unwrap();
    let wake = UnixDatagram::bind(p.join("wakeup.sock")).unwrap();
    let origin = "http://127.0.0.1:4710";
    let (_, session) = call(&app, "POST", "/api/claim", &grant, origin, json!({})).await;
    let before = queue.revision().unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let request = json!({"id":id,"task":"map","project":"demo"});
    let (code, _) = call(
        &app,
        "POST",
        "/api/jobs",
        session["key"].as_str().unwrap(),
        origin,
        request,
    )
    .await;
    assert_eq!(code, 200);
    let mut buffer = [0; 1];
    timeout(Duration::from_secs(1), wake.recv(&mut buffer))
        .await
        .unwrap()
        .unwrap();
    assert_ne!(before, queue.revision().unwrap());
    assert_eq!(queue.get(&id).unwrap().unwrap().state, "queued");
}

#[tokio::test]
async fn update_requests_coalesce_without_parameters_and_never_follow_links() {
    let dir = tempfile::tempdir().unwrap();
    let (app, grant) = fixture(dir.path());
    let origin = "http://127.0.0.1:4710";
    let (_, session) = call(&app, "POST", "/api/claim", &grant, origin, json!({})).await;
    let key = session["key"].as_str().unwrap();
    let marker = dir.path().join("update.requested");
    let path = "/api/update";
    for (token, payload, status) in [
        ("", json!({}), 401),
        (key, json!({"version":"unapproved"}), 400),
    ] {
        assert_eq!(
            call(&app, "POST", path, token, origin, payload).await.0,
            status
        );
        assert!(!marker.exists());
    }
    for new in [true, false] {
        let (code, data) = call(&app, "POST", path, key, origin, json!({})).await;
        assert_eq!(code, 200);
        assert_eq!(data["new"], new);
        assert_eq!(std::fs::metadata(&marker).unwrap().len(), 0);
    }
    std::fs::remove_file(&marker).unwrap();
    let target = dir.path().join("untouched");
    std::os::unix::fs::symlink(&target, &marker).unwrap();
    assert_eq!(
        call(&app, "POST", path, key, origin, json!({})).await.0,
        503
    );
    assert!(!target.exists());
    std::fs::write(dir.path().join("drain"), b"").unwrap();
    assert_eq!(
        call(&app, "POST", path, key, origin, json!({})).await.0,
        409
    );
}

#[tokio::test]
async fn browser_boundary_blocks_cross_site_calls_and_reused_or_mis_scoped_credentials() {
    let root = tempfile::tempdir().unwrap();
    let p = root.path().to_path_buf();
    let (app, grant) = fixture(&p);
    let origin = "http://127.0.0.1:4710";
    assert_eq!(
        call(
            &app,
            "POST",
            "/api/claim",
            &grant,
            "https://outside.invalid",
            json!({})
        )
        .await
        .0,
        403
    );
    assert_eq!(
        call(&app, "GET", "/api/jobs", &grant, origin, json!({}))
            .await
            .0,
        401
    );
    // The full bounded request must arrive before consuming the grant.
    let oversized = json!("x".repeat(16 * 1024));
    assert_eq!(
        call(&app, "POST", "/api/claim", &grant, origin, oversized)
            .await
            .0,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    let (code, session) = call(&app, "POST", "/api/claim", &grant, origin, json!({})).await;
    assert_eq!(code, 200);
    let token = session["key"].as_str().unwrap();
    // A session or an already-used SSH grant must never start a sign-in.
    for credential in [token, &grant] {
        assert_eq!(
            call(
                &app,
                "POST",
                "/api/github",
                credential,
                origin,
                json!({"action":"login"})
            )
            .await
            .0,
            401
        );
    }
    // Replacing the console must preserve sessions and reject a replay.
    drop(app);
    let (app, _) = fixture(&p);
    assert_eq!(
        call(&app, "POST", "/api/claim", &grant, origin, json!({}))
            .await
            .0,
        401
    );
    assert_eq!(
        call(&app, "GET", "/api/jobs", token, origin, json!({}))
            .await
            .0,
        200
    );
    let (code, tools) = call(&app, "GET", "/api/capabilities", token, origin, json!({})).await;
    assert_eq!(code, 200);
    assert!(
        tools["read_tools"]
            .as_array()
            .unwrap()
            .contains(&json!("batch"))
    );
    let desktop = p.join("desktop.requested");
    let start = json!({"action":"start"});
    assert_eq!(
        call(&app, "POST", "/api/desktop", token, "null", start.clone())
            .await
            .0,
        403
    );
    assert!(!desktop.exists());
    assert_eq!(
        call(&app, "POST", "/api/desktop", token, origin, start.clone())
            .await
            .0,
        200
    );
    assert!(desktop.exists());
    let (code, state) = call(&app, "GET", "/api/desktop", token, origin, json!({})).await;
    assert_eq!(code, 200);
    assert_eq!(state["state"], "starting");
    assert_eq!(
        call(
            &app,
            "POST",
            "/api/desktop",
            token,
            origin,
            json!({"action":"stop"})
        )
        .await
        .0,
        409
    );
    assert!(desktop.exists());
    std::fs::write(p.join("drain"), b"1").unwrap();
    assert_eq!(
        call(&app, "POST", "/api/desktop", token, origin, start)
            .await
            .0,
        409
    );
    assert_eq!(
        call(
            &app,
            "POST",
            "/api/desktop",
            token,
            origin,
            json!({"action":"stop","confirmed":true})
        )
        .await
        .0,
        200
    );
    assert!(!desktop.exists());
}

#[tokio::test]
async fn authenticated_status_wakes_an_idle_feed_and_events_reuse_the_fresh_sample() {
    use futures_util::StreamExt;
    use tokio::time::{Duration, timeout};
    let temp = tempfile::tempdir().unwrap();
    let (app, grant) = fixture(temp.path());
    let origin = "http://127.0.0.1:4710";
    let (_, session) = call(&app, "POST", "/api/claim", &grant, origin, json!({})).await;
    let key = session["key"].as_str().unwrap();
    let (code, latest) = call(&app, "GET", "/api/status", key, origin, json!({})).await;
    assert_eq!(code, 200);
    assert!(latest["metrics"]["cores"].as_u64().unwrap() >= 1);
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/events")
                .header("Host", "127.0.0.1:4710")
                .header("Authorization", format!("Bearer {key}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let mut events = response.into_body().into_data_stream();
    let first = timeout(Duration::from_secs(2), events.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let message = std::str::from_utf8(&first)
        .unwrap()
        .trim()
        .strip_prefix("data:")
        .unwrap();
    let event: Value = serde_json::from_str(message).unwrap();
    assert_eq!(event["version"], latest["version"]);
    assert!(event["at"].as_u64() >= latest["at"].as_u64());
    let (_, history) = call(&app, "GET", "/api/history", key, origin, json!({})).await;
    assert!(!history.as_array().unwrap().is_empty());
}

#[tokio::test]
async fn static_assets_revalidate_with_etag_while_api_stays_no_store() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(temp.path().join("app.js"), b"export const ok = true;\n").unwrap();
    let (app, _) = fixture(temp.path());
    let get = |uri: &str, etag: Option<&str>| {
        let mut builder = Request::builder()
            .method("GET")
            .uri(uri)
            .header("Host", "127.0.0.1:4710");
        if let Some(tag) = etag {
            builder = builder.header("If-None-Match", tag);
        }
        app.clone().oneshot(builder.body(Body::empty()).unwrap())
    };
    let first = get("/app.js", None).await.unwrap();
    assert_eq!(first.status(), StatusCode::OK);
    assert_eq!(first.headers()["cache-control"], "private, no-cache");
    let tag = first.headers()["etag"].to_str().unwrap().to_owned();
    let cached = get("/app.js", Some(&tag)).await.unwrap();
    assert_eq!(cached.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(cached.headers()["cache-control"], "private, no-cache");
    assert_eq!(cached.headers()["etag"], tag);
    // A replacement may have the same size, release and last-modified second.
    std::fs::write(temp.path().join("app.js"), b"export const ok = null;\n").unwrap();
    let changed = get("/app.js", Some(&tag)).await.unwrap();
    assert_eq!(changed.status(), StatusCode::OK);
    let next = changed.headers()["etag"].to_str().unwrap().to_owned();
    assert_ne!(tag, next);
    assert_eq!(
        &axum::body::to_bytes(changed.into_body(), 512)
            .await
            .unwrap()[..],
        b"export const ok = null;\n"
    );
    let tags = format!("{tag}, W/{next}");
    assert_eq!(
        get("/app.js", Some(&tags)).await.unwrap().status(),
        StatusCode::NOT_MODIFIED
    );
    std::fs::write(temp.path().join("desktop.html"), b"<!doctype html>").unwrap();
    let page = get("/desktop.html", Some(&tag)).await.unwrap();
    assert_eq!(page.status(), StatusCode::OK);
    assert_eq!(page.headers()["cache-control"], "no-store");
    assert!(!page.headers().contains_key("etag"));
    let api = get("/api/jobs/case.js", Some(&tag)).await.unwrap();
    assert_eq!(api.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(api.headers()["cache-control"], "no-store");
    assert!(!api.headers().contains_key("etag"));
    let missing = get("/missing.js", Some(&tag)).await.unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    assert_eq!(missing.headers()["cache-control"], "no-store");
    let health = get("/health", Some(&tag)).await.unwrap();
    assert_eq!(health.status(), StatusCode::OK);
    assert_eq!(health.headers()["cache-control"], "no-store");
}
