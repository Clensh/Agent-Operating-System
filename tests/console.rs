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

fn fixture(p: &std::path::Path) -> (Router, String) {
    let p = p.to_path_buf();
    let paths = Paths {
        home: p.clone(),
        run: p.clone(),
        data: p.clone(),
        config: p.clone(),
        projects: p.clone(),
    };
    let key = vec![42; 48];
    let grant = grant(&key);
    let app = console::router(paths, key, p.clone()).unwrap();
    (app, grant)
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
    let (code, session) = call(&app, "POST", "/api/claim", &grant, origin, json!({})).await;
    assert_eq!(code, 200);
    let token = session["key"].as_str().unwrap();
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
