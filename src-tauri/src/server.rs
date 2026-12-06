use std::{
    collections::HashSet,
    convert::Infallible,
    net::{Ipv4Addr, SocketAddr},
    path::PathBuf,
    sync::{atomic::Ordering, Arc},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use axum::{
    body::Body,
    extract::{ConnectInfo, DefaultBodyLimit, Path, State},
    http::{header, HeaderMap, HeaderValue, Method, Request, StatusCode},
    middleware::{self, Next},
    response::{
        sse::{Event, KeepAlive},
        IntoResponse, Response, Sse,
    },
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tower_http::cors::{AllowOrigin, CorsLayer};
use uuid::Uuid;

use crate::{
    crypto, discovery,
    state::{self, AppState, Device, Settings, PEER_PORT, PEER_TTL},
    transfer::{
        self, Entry, Item, Offer, Phase, Progress, Record, Relay, RelayAction, SignedOffer,
    },
};

pub type ApiResult<T> = Result<T, ApiError>;

#[derive(Debug, Deserialize, Serialize)]
pub struct ApiError {
    #[serde(skip)]
    pub status: StatusCode,
    pub message: String,
}

impl ApiError {
    fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }
    pub fn bad(message: &str) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }
    pub fn conflict(message: &str) -> Self {
        Self::new(StatusCode::CONFLICT, message)
    }
    pub fn unavailable(message: &str) -> Self {
        Self::new(StatusCode::SERVICE_UNAVAILABLE, message)
    }
    pub fn timeout(message: &str) -> Self {
        Self::new(StatusCode::REQUEST_TIMEOUT, message)
    }
    fn missing() -> Self {
        Self::new(
            StatusCode::NOT_FOUND,
            "This transfer is no longer available",
        )
    }
    fn denied() -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "Invalid Sendit credentials")
    }
    pub fn internal(error: impl std::fmt::Display) -> Self {
        eprintln!("Sendit: {error}");
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Sendit could not finish this operation. Check the connection and available storage.",
        )
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(self)).into_response()
    }
}

fn header_value<'a>(headers: &'a HeaderMap, key: &str) -> &'a str {
    headers
        .get(key)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
}

async fn require_admin(
    State(app): State<Arc<AppState>>,
    request: Request<Body>,
    next: Next,
) -> Response {
    if !crypto::equal(
        header_value(request.headers(), "x-sendit-admin"),
        &app.admin_key,
    ) {
        return ApiError::denied().into_response();
    }
    next.run(request).await
}

#[derive(Serialize)]
struct Snapshot {
    me: Device,
    devices: Vec<Device>,
    records: Vec<Record>,
    settings: Preferences,
}

#[derive(Serialize)]
struct Preferences {
    alias: String,
    receive_dir: PathBuf,
    theme: String,
    trust_enabled: bool,
    trusted: HashSet<String>,
}

impl From<Settings> for Preferences {
    fn from(settings: Settings) -> Self {
        Self {
            alias: settings.alias,
            receive_dir: settings.receive_dir,
            theme: settings.theme,
            trust_enabled: settings.trust_enabled,
            trusted: settings.trusted,
        }
    }
}

async fn snapshot(State(app): State<Arc<AppState>>) -> Json<Snapshot> {
    let settings = app.settings.read().await.clone();
    let mut devices: Vec<_> = app
        .nearby
        .read()
        .await
        .values()
        .filter(|peer| peer.seen.elapsed() < PEER_TTL)
        .map(|peer| peer.device.clone())
        .collect();
    devices.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then(a.id.cmp(&b.id))
    });

    let entries: Vec<_> = app.entries.read().await.values().cloned().collect();
    let mut records = Vec::with_capacity(entries.len());
    for entry in entries {
        records.push(entry.record().await);
    }
    let live_ids: HashSet<_> = records.iter().map(|record| record.id).collect();
    records.extend(
        app.history
            .lock()
            .await
            .iter()
            .filter(|record| !live_ids.contains(&record.id))
            .map(|history| history.record()),
    );
    records.sort_by(|a, b| b.created.cmp(&a.created).then(a.id.cmp(&b.id)));
    Json(Snapshot {
        me: app.device().await,
        devices,
        records,
        settings: settings.into(),
    })
}

async fn updates(State(app): State<Arc<AppState>>) -> impl IntoResponse {
    let mut updates = app.events.subscribe();
    Sse::new(async_stream::stream! {
        yield Ok::<_, Infallible>(Event::default().data("ready"));
        loop {
            match updates.recv().await {
                Ok(()) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    yield Ok(Event::default().data("update"));
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    })
    .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}

async fn verify_pin(app: &AppState, address: SocketAddr, supplied: Option<&str>) -> ApiResult<()> {
    let settings = app.settings.read().await;
    let Some(pin) = &settings.pin else {
        return Ok(());
    };
    let mut attempts = app.attempts.lock().await;
    let attempt = attempts.entry(address.ip()).or_insert((0, Instant::now()));
    if attempt.1.elapsed() >= Duration::from_secs(60) {
        *attempt = (0, Instant::now());
    }
    if attempt.0 >= 6 {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many PIN attempts. Try again in a minute.",
        ));
    }
    if supplied.is_some_and(|value| crypto::equal(value, pin)) {
        attempts.remove(&address.ip());
        Ok(())
    } else {
        attempt.0 += 1;
        Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "Enter the receiving device’s four-digit PIN",
        ))
    }
}

#[derive(Deserialize)]
struct Decision {
    accept: bool,
    #[serde(default)]
    trust: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsPatch {
    alias: Option<String>,
    receive_dir: Option<PathBuf>,
    theme: Option<String>,
    trust_enabled: Option<bool>,
    remove_trusted: Option<HashSet<String>>,
}

async fn save_settings(
    State(app): State<Arc<AppState>>,
    Json(patch): Json<SettingsPatch>,
) -> ApiResult<StatusCode> {
    let mut current = app.settings.write().await;
    let mut settings = current.clone();
    if let Some(alias) = patch.alias {
        settings.alias = alias.trim().to_owned();
    }
    if let Some(receive_dir) = patch.receive_dir {
        settings.receive_dir = receive_dir;
    }
    if let Some(theme) = patch.theme {
        settings.theme = theme;
    }
    if let Some(trust_enabled) = patch.trust_enabled {
        settings.trust_enabled = trust_enabled;
    }
    if let Some(removed) = patch.remove_trusted {
        settings.trusted.retain(|id| !removed.contains(id));
    }
    settings
        .validate()
        .map_err(|error| ApiError::new(StatusCode::BAD_REQUEST, error.to_string()))?;
    app.persist_settings(&settings)
        .map_err(ApiError::internal)?;
    *current = settings;
    app.changed();
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct SendOffer {
    id: Uuid,
    target: String,
    item: Item,
    pin: Option<String>,
}

async fn create_offer(
    State(app): State<Arc<AppState>>,
    Json(request): Json<SendOffer>,
) -> ApiResult<Json<Progress>> {
    request.item.validate()?;
    if app.id == request.target {
        return Err(ApiError::bad("Choose another device"));
    }
    let previous = app.entries.read().await.get(&request.id).cloned();
    if let Some(entry) = previous {
        if !entry.is_sender()
            || entry.offer.target != request.target
            || entry.offer.item != request.item
        {
            return Err(ApiError::conflict("Transfer ID already exists"));
        }
        return Ok(Json(register_relay(&app, &entry).await?));
    }

    let peer = app
        .nearby
        .read()
        .await
        .get(&request.target)
        .filter(|peer| peer.seen.elapsed() < PEER_TTL)
        .cloned()
        .ok_or_else(|| ApiError::unavailable("This device is offline"))?;
    let offer = Offer {
        id: request.id,
        sender: app.device().await,
        target: request.target,
        item: request.item,
        token: crypto::secret(),
        pin: request.pin,
        proxied: false,
    };
    let packet = SignedOffer {
        signature: crypto::sign(&app.signing, &offer).map_err(ApiError::internal)?,
        offer: offer.clone(),
    };
    let relay = Relay {
        target: peer.device.clone(),
        client: crypto::client(peer.fingerprint.clone()).map_err(ApiError::internal)?,
        initial: peer,
        packet,
        request: tokio::sync::Mutex::new(()),
    };
    let entry = Arc::new(Entry::new(offer, Some(relay)));
    insert(&app, entry.clone()).await?;
    Ok(Json(register_relay(&app, &entry).await?))
}

async fn register_relay(app: &AppState, entry: &Arc<Entry>) -> ApiResult<Progress> {
    let result = entry.relay_request(app, RelayAction::Offer).await;
    if result.as_ref().is_err_and(|error| {
        matches!(
            error.status,
            StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS
        )
    }) {
        let mut entries = app.entries.write().await;
        if entries
            .get(&entry.offer.id)
            .is_some_and(|current| Arc::ptr_eq(current, entry))
        {
            entries.remove(&entry.offer.id);
            app.changed();
        }
    }
    result
}

async fn insert(app: &AppState, entry: Arc<Entry>) -> ApiResult<()> {
    {
        let mut entries = app.entries.write().await;
        if entries.contains_key(&entry.offer.id) {
            return Err(ApiError::conflict(
                "Transfer ID already exists. Retry in a moment.",
            ));
        }
        if entries.len() >= 2048 {
            return Err(ApiError::unavailable("Too many active transfers"));
        }
        entries.insert(entry.offer.id, entry);
    }
    app.changed();
    Ok(())
}

async fn peer_offer(
    State(app): State<Arc<AppState>>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Json(packet): Json<SignedOffer>,
) -> ApiResult<Json<Progress>> {
    let offer = packet.offer;
    if offer.target != app.id
        || offer.proxied
        || !transfer::valid_hash(&offer.token)
        || offer.sender.name.trim().is_empty()
        || offer.sender.name.chars().count() > 48
        || offer.sender.name.chars().any(char::is_control)
    {
        return Err(ApiError::bad("Invalid transfer offer"));
    }
    offer.item.validate()?;
    crypto::verify(&offer.sender.id, &offer, &packet.signature).map_err(|_| ApiError::denied())?;
    let previous = app.entries.read().await.get(&offer.id).cloned();
    if let Some(entry) = previous {
        if entry.relay.is_none() && entry.offer == offer {
            return Ok(Json(entry.progress().await));
        }
        return Err(ApiError::conflict("Transfer ID already exists"));
    }
    verify_pin(&app, address, offer.pin.as_deref()).await?;
    let settings = app.settings.read().await;
    let auto = settings.trust_enabled && settings.trusted.contains(&offer.sender.id);
    drop(settings);
    let entry = Arc::new(Entry::new(offer, None));
    insert(&app, entry.clone()).await?;
    let progress = if auto {
        entry.decide(&app, true, false).await?
    } else {
        entry.progress().await
    };
    Ok(Json(progress))
}

async fn entry(app: &AppState, id: Uuid) -> ApiResult<Arc<Entry>> {
    app.entries
        .read()
        .await
        .get(&id)
        .cloned()
        .ok_or_else(ApiError::missing)
}

async fn sender_entry(app: &AppState, id: Uuid) -> ApiResult<Arc<Entry>> {
    let entry = entry(app, id).await?;
    entry
        .is_sender()
        .then_some(entry)
        .ok_or_else(ApiError::missing)
}

async fn recipient_entry(app: &AppState, id: Uuid) -> ApiResult<Arc<Entry>> {
    let entry = entry(app, id).await?;
    (!entry.is_sender())
        .then_some(entry)
        .ok_or_else(ApiError::missing)
}

async fn peer_entry(app: &AppState, headers: &HeaderMap, id: Uuid) -> ApiResult<Arc<Entry>> {
    let entry = recipient_entry(app, id).await?;
    if crypto::equal(
        header_value(headers, "x-sendit-transfer"),
        &entry.offer.token,
    ) {
        Ok(entry)
    } else {
        Err(ApiError::missing())
    }
}

async fn status(
    State(app): State<Arc<AppState>>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Progress>> {
    let entry = sender_entry(&app, id).await?;
    Ok(Json(entry.relay_request(&app, RelayAction::Status).await?))
}

async fn status_peer(
    State(app): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Progress>> {
    Ok(Json(peer_entry(&app, &headers, id).await?.progress().await))
}

async fn decide(
    State(app): State<Arc<AppState>>,
    Path(id): Path<Uuid>,
    Json(decision): Json<Decision>,
) -> ApiResult<Json<Progress>> {
    let entry = recipient_entry(&app, id).await?;
    Ok(Json(
        entry.decide(&app, decision.accept, decision.trust).await?,
    ))
}

fn chunk_info(headers: &HeaderMap) -> ApiResult<(u64, u64, String)> {
    let offset = header_value(headers, "x-sendit-offset")
        .parse()
        .map_err(|_| ApiError::bad("Missing chunk offset"))?;
    let length: u64 = header_value(headers, "x-sendit-length")
        .parse()
        .map_err(|_| ApiError::bad("Missing chunk length"))?;
    let checksum = header_value(headers, "x-sendit-checksum").to_owned();
    if length > transfer::CHUNK as u64 || !transfer::valid_hash(&checksum) {
        return Err(ApiError::bad("Invalid chunk length or hash"));
    }
    Ok((offset, length, checksum))
}

async fn put_chunk(
    State(app): State<Arc<AppState>>,
    Path(id): Path<Uuid>,
    request: Request<Body>,
) -> ApiResult<Json<Progress>> {
    let entry = sender_entry(&app, id).await?;
    let (offset, length, checksum) = chunk_info(request.headers())?;
    let body = request.into_body();
    Ok(Json(
        entry
            .relay_request(
                &app,
                RelayAction::Chunk {
                    offset,
                    length,
                    checksum,
                    body,
                },
            )
            .await?,
    ))
}

async fn put_peer_chunk(
    State(app): State<Arc<AppState>>,
    Path(id): Path<Uuid>,
    request: Request<Body>,
) -> ApiResult<Json<Progress>> {
    let entry = peer_entry(&app, request.headers(), id).await?;
    let (offset, length, checksum) = chunk_info(request.headers())?;
    Ok(Json(
        entry
            .write_chunk(&app, offset, length, &checksum, request.into_body())
            .await?,
    ))
}

async fn require_transport(
    State((app, tls)): State<(Arc<AppState>, bool)>,
    request: Request<Body>,
    next: Next,
) -> Response {
    if app.settings.read().await.tls != tls {
        return ApiError::new(
            StatusCode::UPGRADE_REQUIRED,
            "The receiver changed its encryption setting; retry after it rediscovers this device.",
        )
        .into_response();
    }
    next.run(request).await
}

fn control_routes(app: Arc<AppState>, dev_origin: Option<HeaderValue>) -> Router {
    let origins = [
        "tauri://localhost",
        "http://tauri.localhost",
        "https://tauri.localhost",
    ];
    Router::new()
        .route("/api/snapshot", get(snapshot))
        .route("/api/events", get(updates))
        .route("/api/offers", post(create_offer))
        .route("/api/transfers/{id}", get(status).put(put_chunk))
        .route("/api/transfers/{id}/decision", post(decide))
        .route("/api/settings", post(save_settings))
        .route_layer(middleware::from_fn_with_state(app.clone(), require_admin))
        .layer(
            CorsLayer::new()
                .allow_origin(AllowOrigin::predicate(move |origin, _| {
                    origins.iter().any(|allowed| origin == *allowed)
                        || dev_origin.as_ref() == Some(origin)
                }))
                .allow_methods([Method::GET, Method::POST, Method::PUT])
                .allow_headers([
                    header::CONTENT_TYPE,
                    "x-sendit-admin".parse().unwrap(),
                    "x-sendit-offset".parse().unwrap(),
                    "x-sendit-length".parse().unwrap(),
                    "x-sendit-checksum".parse().unwrap(),
                ]),
        )
        .layer(DefaultBodyLimit::max(256 * 1024))
        .with_state(app)
}

fn peer_routes(app: Arc<AppState>, tls: bool) -> Router {
    Router::new()
        .route("/peer/offers", post(peer_offer))
        .route("/peer/transfers/{id}", get(status_peer).put(put_peer_chunk))
        .route_layer(middleware::from_fn_with_state(
            (app.clone(), tls),
            require_transport,
        ))
        .layer(DefaultBodyLimit::max(256 * 1024))
        .with_state(app)
}

pub async fn start(
    dir: PathBuf,
    fallback: PathBuf,
    dev_origin: Option<HeaderValue>,
) -> anyhow::Result<(Arc<AppState>, u16)> {
    let ips = state::local_ips()
        .into_iter()
        .chain([Ipv4Addr::LOCALHOST])
        .map(Into::into)
        .collect();
    let (tls_config, fingerprint) = crypto::tls(ips).await?;
    let app = AppState::new(dir, fallback, fingerprint)?;
    let control = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let control_port = control.local_addr()?.port();
    let plain = match TcpListener::bind((Ipv4Addr::UNSPECIFIED, PEER_PORT)).await {
        Ok(listener) => listener,
        Err(_) => TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).await?,
    };
    app.http_port
        .store(plain.local_addr()?.port(), Ordering::Relaxed);
    let secure = match std::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, PEER_PORT + 1)) {
        Ok(listener) => listener,
        Err(_) => std::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0))?,
    };
    secure.set_nonblocking(true)?;
    app.https_port
        .store(secure.local_addr()?.port(), Ordering::Relaxed);
    let control_router = control_routes(app.clone(), dev_origin);
    let plain_router = peer_routes(app.clone(), false);
    let secure_router = peer_routes(app.clone(), true);
    tokio::spawn(async move {
        if let Err(error) = axum::serve(control, control_router).await {
            eprintln!("Sendit control server: {error}");
        }
    });
    tokio::spawn(async move {
        if let Err(error) = axum::serve(
            plain,
            plain_router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        {
            eprintln!("Sendit LAN server: {error}");
        }
    });
    let secure_server = axum_server::from_tcp_rustls(secure, tls_config)?;
    tokio::spawn(async move {
        if let Err(error) = secure_server
            .serve(secure_router.into_make_service_with_connect_info::<SocketAddr>())
            .await
        {
            eprintln!("Sendit HTTPS server: {error}");
        }
    });
    discovery::start(app.clone());
    maintenance(app.clone());
    Ok((app, control_port))
}

fn maintenance(app: Arc<AppState>) {
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(Duration::from_secs(30));
        loop {
            timer.tick().await;
            app.attempts
                .lock()
                .await
                .retain(|_, (_, time)| time.elapsed() < Duration::from_secs(60));
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            let entries: Vec<_> = app.entries.read().await.values().cloned().collect();
            let mut archive = Vec::new();
            let mut old = Vec::new();
            for entry in entries {
                let phase = entry.progress().await.phase;
                if now.saturating_sub(entry.created) > 43_200_000 {
                    old.push(entry);
                } else if matches!(phase, Phase::Complete | Phase::Declined) {
                    archive.push(entry);
                }
            }
            archive.sort_by_key(|entry| std::cmp::Reverse(entry.created));
            old.extend(archive.into_iter().skip(100));
            if !old.is_empty() {
                let mut entries = app.entries.write().await;
                for entry in &old {
                    entries.remove(&entry.offer.id);
                }
                drop(entries);
                app.changed();
            }
        }
    });
}

#[cfg(test)]
mod tests;
