use super::*;
use reqwest::{Client, RequestBuilder, Response};
use serde_json::{json, Value};
use tempfile::TempDir;

struct Running {
    _data: TempDir,
    app: Arc<AppState>,
    receive_dir: PathBuf,
    control: String,
    lan: String,
    client: Client,
}

impl Running {
    async fn launch(tls: bool, pin: Option<&str>) -> Self {
        let data = tempfile::tempdir().unwrap();
        let receive_dir = data.path().join("received");
        let settings = Settings {
            receive_dir: receive_dir.clone(),
            tls,
            pin: pin.map(str::to_owned),
            trust_enabled: true,
            ..Settings::default()
        };
        std::fs::write(
            data.path().join("settings.json"),
            serde_json::to_vec(&settings).unwrap(),
        )
        .unwrap();
        let (app, port) = start(data.path().to_owned(), receive_dir.clone(), None)
            .await
            .unwrap();
        let protocol = if tls { "https" } else { "http" };
        let lan = format!("{protocol}://127.0.0.1:{}", app.lan_port(tls));
        let client = crypto::client(tls.then(|| app.fingerprint.clone())).unwrap();
        Self {
            _data: data,
            app,
            receive_dir,
            control: format!("http://127.0.0.1:{port}"),
            lan,
            client,
        }
    }

    fn admin(&self, method: Method, path: &str) -> RequestBuilder {
        self.client
            .request(method, format!("{}/api/{path}", self.control))
            .header("x-sendit-admin", &self.app.admin_key)
    }

    async fn find(&self, receiver: &Self, tls: bool) {
        self.app
            .update_peer(state::Nearby {
                device: receiver.app.device().await,
                ip: Ipv4Addr::LOCALHOST,
                port: receiver.app.lan_port(tls),
                fingerprint: tls.then(|| receiver.app.fingerprint.clone()),
                seen: Instant::now(),
            })
            .await;
    }
}

async fn success(request: RequestBuilder) -> Response {
    let response = request.send().await.unwrap();
    let status = response.status();
    if !status.is_success() {
        panic!(
            "Unexpected response {status}: {}",
            response.text().await.unwrap()
        );
    }
    response
}

async fn progress(request: RequestBuilder) -> Progress {
    success(request).await.json().await.unwrap()
}

fn file_offer(id: Uuid, target: &str, name: &str, bytes: &[u8], relative: Option<&str>) -> Value {
    json!({
        "id": id,
        "target": target,
        "item": {
            "name": name,
            "size": bytes.len(),
            "sha256": crypto::sha256(bytes),
            "relative": relative,
        },
    })
}

fn chunk(request: RequestBuilder, offset: usize, bytes: &[u8], checksum: &str) -> RequestBuilder {
    request
        .header("content-type", "application/octet-stream")
        .header("x-sendit-offset", offset)
        .header("x-sendit-length", bytes.len())
        .header("x-sendit-checksum", checksum)
        .body(bytes.to_vec())
}

#[tokio::test]
async fn peer_listener_exposes_only_the_native_protocol() {
    let host = Running::launch(false, None).await;
    for (method, path) in [
        (Method::GET, "/"),
        (Method::GET, "/assets/index.js"),
        (Method::GET, "/manifest.webmanifest"),
        (Method::POST, "/api/join"),
        (Method::GET, "/api/snapshot"),
    ] {
        let response = host
            .client
            .request(method, format!("{}{path}", host.lan))
            .header("x-sendit-admin", &host.app.admin_key)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
    }

    let response = host
        .client
        .get(format!("{}/api/snapshot", host.control))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let snapshot: Value = success(host.admin(Method::GET, "snapshot"))
        .await
        .json()
        .await
        .unwrap();
    assert!(snapshot.get("pairing").is_none());
    assert!(snapshot.get("invite").is_none());
    assert!(snapshot["settings"].get("pin").is_none());
}

#[tokio::test]
async fn native_transfer_resumes_after_rejected_chunk() {
    let sender = Running::launch(false, None).await;
    let receiver = Running::launch(false, None).await;
    sender.find(&receiver, false).await;
    let mut updates = success(receiver.admin(Method::GET, "events")).await;
    let first = updates.chunk().await.unwrap().unwrap();
    assert!(String::from_utf8_lossy(&first).contains("data: ready"));

    let id = Uuid::new_v4();
    let transfer = format!("transfers/{id}");
    let mut content = vec![91; transfer::CHUNK];
    content.extend_from_slice(b"final piece");
    let (head, tail) = content.split_at(transfer::CHUNK);
    let offer = file_offer(
        id,
        &receiver.app.id,
        "video.mp4",
        &content,
        Some("Holiday/video.mp4"),
    );
    let send = || sender.admin(Method::POST, "offers").json(&offer);
    let upload = || sender.admin(Method::PUT, &transfer);
    assert_eq!(progress(send()).await.phase, Phase::Pending);
    let update = updates.chunk().await.unwrap().unwrap();
    assert!(String::from_utf8_lossy(&update).contains("data: update"));
    let rejected = chunk(upload(), 0, tail, &crypto::sha256(tail))
        .send()
        .await
        .unwrap();
    assert_eq!(rejected.status(), StatusCode::CONFLICT);

    let approve = receiver
        .admin(Method::POST, &format!("{transfer}/decision"))
        .json(&json!({"accept": true}));
    assert_eq!(progress(approve).await.phase, Phase::Accepted);
    assert_eq!(
        progress(chunk(upload(), 0, head, &crypto::sha256(head)))
            .await
            .offset,
        head.len() as u64
    );
    let corrupt = chunk(
        upload(),
        head.len(),
        tail,
        &crypto::sha256(b"wrong checksum"),
    );
    assert_eq!(corrupt.send().await.unwrap().status(), StatusCode::CONFLICT);
    let resumed = progress(send()).await;
    assert_eq!(resumed.phase, Phase::Accepted);
    assert_eq!(resumed.offset, head.len() as u64);
    assert_eq!(
        progress(chunk(upload(), head.len(), tail, &crypto::sha256(tail)))
            .await
            .phase,
        Phase::Complete
    );
    assert_eq!(
        tokio::fs::read(receiver.receive_dir.join("Holiday/video.mp4"))
            .await
            .unwrap(),
        content
    );

    let id = Uuid::new_v4();
    let transfer = format!("transfers/{id}");
    let original = b"good bytes";
    let wrong = b"bad bytes!";
    let offer = file_offer(id, &receiver.app.id, "Échantillon.apk", original, None);
    assert_eq!(
        progress(sender.admin(Method::POST, "offers").json(&offer))
            .await
            .phase,
        Phase::Pending
    );
    progress(
        receiver
            .admin(Method::POST, &format!("{transfer}/decision"))
            .json(&json!({"accept": true})),
    )
    .await;
    let upload = || sender.admin(Method::PUT, &transfer);
    assert_eq!(
        chunk(upload(), 0, wrong, &crypto::sha256(wrong))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        progress(sender.admin(Method::GET, &transfer)).await.offset,
        0
    );
    assert_eq!(
        progress(chunk(upload(), 0, original, &crypto::sha256(original)))
            .await
            .phase,
        Phase::Complete
    );
    assert_eq!(
        tokio::fs::read(receiver.receive_dir.join("Échantillon.apk"))
            .await
            .unwrap(),
        original
    );
}

#[tokio::test]
async fn signed_peer_relay_uses_tls_pin_and_trust() {
    let sender = Running::launch(false, None).await;
    let receiver = Running::launch(true, Some("2468")).await;
    let plain_url = format!(
        "http://127.0.0.1:{}/peer/offers",
        receiver.app.lan_port(false)
    );
    assert_eq!(
        sender.client.post(plain_url).send().await.unwrap().status(),
        StatusCode::UPGRADE_REQUIRED
    );
    assert!(crypto::client(Some(crypto::secret()))
        .unwrap()
        .get(&receiver.lan)
        .send()
        .await
        .is_err());
    sender.find(&receiver, true).await;

    let create = |id, pin| {
        sender.admin(Method::POST, "offers").json(&json!({
            "id": id,
            "target": receiver.app.id,
            "item": {"name": "Text message", "size": 9, "text": "local LAN"},
            "pin": pin,
        }))
    };
    let id = Uuid::new_v4();
    let bad = create(id, "0000").send().await.unwrap();
    assert_eq!(bad.status(), StatusCode::FORBIDDEN);
    assert_eq!(progress(create(id, "2468")).await.phase, Phase::Pending);
    let decision = receiver
        .admin(Method::POST, &format!("transfers/{id}/decision"))
        .json(&json!({"accept": true, "trust": true}));
    assert_eq!(progress(decision).await.phase, Phase::Complete);
    assert_eq!(
        progress(sender.admin(Method::GET, &format!("transfers/{id}")))
            .await
            .phase,
        Phase::Complete
    );

    success(
        receiver
            .admin(Method::POST, "settings")
            .json(&json!({"theme": "dark"})),
    )
    .await;
    assert_eq!(
        progress(create(Uuid::new_v4(), "2468")).await.phase,
        Phase::Complete
    );

    let id = Uuid::new_v4();
    let transfer = format!("transfers/{id}");
    let content = b"file over TLS";
    let mut offer = file_offer(id, &receiver.app.id, "archive.zip", content, None);
    offer["pin"] = json!("2468");
    assert_eq!(
        progress(sender.admin(Method::POST, "offers").json(&offer))
            .await
            .phase,
        Phase::Accepted
    );
    let upload = sender.admin(Method::PUT, &transfer);
    assert_eq!(
        progress(chunk(upload, 0, content, &crypto::sha256(content)))
            .await
            .phase,
        Phase::Complete
    );
    assert_eq!(
        tokio::fs::read(receiver.receive_dir.join("archive.zip"))
            .await
            .unwrap(),
        content
    );

    success(
        receiver
            .admin(Method::POST, "settings")
            .json(&json!({"remove_trusted": [sender.app.id]})),
    )
    .await;
    assert_eq!(
        progress(create(Uuid::new_v4(), "2468")).await.phase,
        Phase::Pending
    );
}
