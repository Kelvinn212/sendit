use std::{
    io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{body::Body, http::StatusCode};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncSeekExt, AsyncWriteExt},
    sync::Mutex,
};
use uuid::Uuid;

use crate::{
    crypto,
    server::{ApiError, ApiResult},
    state::{AppState, Device, Nearby},
};

pub const CHUNK: usize = 4 * 1024 * 1024;
pub const MAX_TEXT: usize = 32 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Item {
    pub name: String,
    pub size: u64,
    pub sha256: Option<String>,
    pub text: Option<String>,
    pub relative: Option<String>,
    pub version: Option<String>,
}

impl Item {
    pub fn validate(&self) -> ApiResult<()> {
        if !valid_part(&self.name) || self.size > 9_007_199_254_740_991 {
            return Err(ApiError::bad("Invalid filename or size"));
        }
        if self
            .version
            .as_ref()
            .is_some_and(|version| version.len() > 120 || version.chars().any(char::is_control))
        {
            return Err(ApiError::bad("Invalid package version"));
        }
        if let Some(relative) = &self.relative {
            if relative.len() > 1024
                || relative.split('/').count() > 24
                || !relative.split('/').all(valid_part)
                || relative.rsplit('/').next() != Some(&self.name)
            {
                return Err(ApiError::bad("Invalid folder path"));
            }
        }
        if let Some(text) = &self.text {
            if text.trim().is_empty()
                || text.len() > MAX_TEXT
                || self.size != text.len() as u64
                || self.relative.is_some()
                || self.sha256.is_some()
            {
                return Err(ApiError::bad("Text messages can contain up to 32 KB"));
            }
        } else if !self.sha256.as_deref().is_some_and(valid_hash) {
            return Err(ApiError::bad("Missing or invalid SHA-256 checksum"));
        }
        Ok(())
    }
}

fn valid_part(part: &str) -> bool {
    !part.is_empty()
        && part != "."
        && part != ".."
        && part.len() <= 255
        && !part
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\'))
}

pub fn valid_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn portable(part: &str) -> String {
    #[cfg(target_os = "windows")]
    {
        let mut safe: String = part
            .chars()
            .map(|c| {
                if matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        safe.truncate(safe.trim_end_matches(['.', ' ']).len());
        let root = safe.split('.').next().unwrap_or("").to_ascii_uppercase();
        if safe.is_empty()
            || [
                "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7",
                "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8",
                "LPT9", "COM¹", "COM²", "COM³", "LPT¹", "LPT²", "LPT³",
            ]
            .contains(&root.as_str())
        {
            safe.insert(0, '_');
        }
        safe
    }
    #[cfg(not(target_os = "windows"))]
    {
        part.to_owned()
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Offer {
    pub id: Uuid,
    pub sender: Device,
    pub target: String,
    pub item: Item,
    pub token: String,
    pub pin: Option<String>,
    // Kept in the signed wire format for existing native peers.
    pub proxied: bool,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct SignedOffer {
    pub offer: Offer,
    pub signature: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Pending,
    Accepted,
    Declined,
    Complete,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Progress {
    pub phase: Phase,
    pub offset: u64,
    pub speed: f64,
}

struct TransferData {
    progress: Progress,
    path: Option<PathBuf>,
    temp: Option<tempfile::TempPath>,
    digest: Sha256,
    last_chunk: Option<tokio::time::Instant>,
}

pub struct Relay {
    pub target: Device,
    pub initial: Nearby,
    pub client: reqwest::Client,
    pub packet: SignedOffer,
    pub request: Mutex<()>,
}

pub struct Entry {
    pub offer: Offer,
    pub created: u64,
    pub relay: Option<Relay>,
    data: Mutex<TransferData>,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct History {
    pub id: Uuid,
    pub item: Item,
    pub device: Device,
    pub direction: String,
    pub created: u64,
    pub path: Option<PathBuf>,
}

#[derive(Clone, Serialize)]
pub struct Record {
    pub id: Uuid,
    pub item: Item,
    pub device: Device,
    pub direction: String,
    pub created: u64,
    pub phase: Phase,
    pub offset: u64,
    pub speed: f64,
    pub can_open: bool,
    pub trustable: bool,
}

impl History {
    pub fn record(&self) -> Record {
        Record {
            id: self.id,
            item: self.item.clone(),
            device: self.device.clone(),
            direction: self.direction.clone(),
            created: self.created,
            phase: Phase::Complete,
            offset: self.item.size,
            speed: 0.0,
            can_open: self.path.is_some(),
            trustable: false,
        }
    }
}

impl Entry {
    pub fn new(offer: Offer, relay: Option<Relay>) -> Self {
        Self {
            offer,
            relay,
            created: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
            data: Mutex::new(TransferData {
                progress: Progress {
                    phase: Phase::Pending,
                    offset: 0,
                    speed: 0.0,
                },
                path: None,
                temp: None,
                digest: Sha256::new(),
                last_chunk: None,
            }),
        }
    }

    pub fn is_sender(&self) -> bool {
        self.relay.is_some()
    }

    pub async fn progress(&self) -> Progress {
        self.data.lock().await.progress.clone()
    }

    pub async fn path(&self) -> Option<PathBuf> {
        self.data.lock().await.path.clone()
    }

    pub async fn record(&self) -> Record {
        let (device, direction) = self.counterparty();
        let data = self.data.lock().await;
        Record {
            id: self.offer.id,
            item: self.offer.item.clone(),
            device: device.clone(),
            direction: direction.into(),
            created: self.created,
            phase: data.progress.phase,
            offset: data.progress.offset,
            speed: data.progress.speed,
            can_open: data.path.is_some(),
            trustable: !self.is_sender(),
        }
    }

    fn counterparty(&self) -> (&Device, &'static str) {
        match &self.relay {
            Some(relay) => (&relay.target, "sent"),
            None => (&self.offer.sender, "received"),
        }
    }

    pub async fn decide(&self, state: &AppState, accept: bool, trust: bool) -> ApiResult<Progress> {
        let mut data = self.data.lock().await;
        if data.progress.phase != Phase::Pending {
            return Ok(data.progress.clone());
        }
        if accept && trust {
            let mut settings = state.settings.write().await;
            let mut next = settings.clone();
            next.trusted.insert(self.offer.sender.id.clone());
            state.persist_settings(&next).map_err(ApiError::internal)?;
            *settings = next;
        }
        data.progress.phase = if !accept {
            Phase::Declined
        } else if self.offer.item.text.is_some() {
            Phase::Complete
        } else {
            Phase::Accepted
        };
        if data.progress.phase == Phase::Complete {
            self.remember(state, &data).await;
        }
        state.changed();
        Ok(data.progress.clone())
    }

    pub async fn write_chunk(
        &self,
        state: &AppState,
        offset: u64,
        length: u64,
        checksum: &str,
        body: Body,
    ) -> ApiResult<Progress> {
        let mut data = self.data.lock().await;
        if data.progress.phase == Phase::Complete {
            return Ok(data.progress.clone());
        }
        if data.progress.phase != Phase::Accepted {
            return Err(ApiError::conflict("Waiting for the receiver to accept"));
        }
        if offset != data.progress.offset {
            return Err(ApiError::conflict(
                "Transfer position changed. Retry to resume.",
            ));
        }
        let size = self.offer.item.size;
        if length > CHUNK as u64
            || length > size.saturating_sub(offset)
            || (length == 0 && offset < size)
            || !valid_hash(checksum)
        {
            return Err(ApiError::bad("Invalid chunk size or checksum"));
        }
        if data.temp.is_none() {
            let base = state.settings.read().await.receive_dir.clone();
            let folder = destination(&base, self.offer.item.relative.as_deref()).await?;
            data.temp = Some(
                tempfile::Builder::new()
                    .prefix(".sendit-")
                    .suffix(".partial")
                    .tempfile_in(&folder)
                    .map_err(ApiError::internal)?
                    .into_temp_path(),
            );
        }
        let path = data.temp.as_ref().expect("temporary path assigned");
        let folder = path
            .parent()
            .expect("temporary file has a parent")
            .to_owned();
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .open(&**path)
            .await
            .map_err(ApiError::internal)?;
        file.set_len(offset).await.map_err(ApiError::internal)?;
        file.seek(io::SeekFrom::Start(offset))
            .await
            .map_err(ApiError::internal)?;
        let started = tokio::time::Instant::now();
        let mut digest = data.digest.clone();
        if let Err(error) = tokio::time::timeout(
            Duration::from_secs(45),
            stream_chunk(&mut file, body, length, checksum, &mut digest),
        )
        .await
        .unwrap_or_else(|_| Err(ApiError::timeout("Chunk timed out")))
        {
            let _ = file.set_len(offset).await;
            return Err(error);
        }
        file.flush().await.map_err(ApiError::internal)?;
        drop(file);
        let end = offset + length;
        if end == size
            && self.offer.item.sha256.as_deref()
                != Some(hex::encode(digest.clone().finalize()).as_str())
        {
            data.temp = None;
            data.digest = Sha256::new();
            data.progress.offset = 0;
            data.progress.speed = 0.0;
            state.changed();
            return Err(ApiError::conflict(
                "File checksum mismatch. Retry to restart the file.",
            ));
        }
        let elapsed = data
            .last_chunk
            .unwrap_or(started)
            .elapsed()
            .as_secs_f64()
            .max(0.001);
        let speed = length as f64 / elapsed;
        data.progress.speed = if data.progress.speed > 0.0 {
            0.65 * data.progress.speed + 0.35 * speed
        } else {
            speed
        };
        data.last_chunk = Some(tokio::time::Instant::now());
        data.progress.offset = end;
        data.digest = digest;
        if end == size {
            let name = portable(&self.offer.item.name);
            store_file(&mut data, &folder, &name)?;
            self.remember(state, &data).await;
        }
        state.changed();
        Ok(data.progress.clone())
    }

    async fn remember(&self, state: &AppState, data: &TransferData) {
        let (device, direction) = self.counterparty();
        if let Err(error) = state
            .add_history(History {
                id: self.offer.id,
                item: self.offer.item.clone(),
                device: device.clone(),
                direction: direction.into(),
                created: self.created,
                path: (direction == "received")
                    .then(|| data.path.clone())
                    .flatten(),
            })
            .await
        {
            eprintln!("Sendit could not save transfer history: {error}");
        }
    }

    pub async fn relay_request(
        &self,
        state: &AppState,
        action: RelayAction,
    ) -> ApiResult<Progress> {
        let relay = self
            .relay
            .as_ref()
            .ok_or_else(|| ApiError::bad("Unknown relay"))?;
        let _request = relay.request.lock().await;
        let peer = state
            .nearby
            .read()
            .await
            .get(&relay.target.id)
            .cloned()
            .unwrap_or_else(|| relay.initial.clone());
        let client = if peer.fingerprint == relay.initial.fingerprint {
            relay.client.clone()
        } else {
            crypto::client(peer.fingerprint.clone()).map_err(ApiError::internal)?
        };
        let base = peer.url();
        let id = self.offer.id;
        let request = match action {
            RelayAction::Offer => client
                .post(format!("{base}/peer/offers"))
                .json(&relay.packet),
            RelayAction::Status => client.get(format!("{base}/peer/transfers/{id}")),
            RelayAction::Chunk {
                offset,
                length,
                checksum,
                body,
            } => client
                .put(format!("{base}/peer/transfers/{id}"))
                .header("x-sendit-offset", offset)
                .header("x-sendit-length", length)
                .header("x-sendit-checksum", checksum)
                .header("content-type", "application/octet-stream")
                .body(reqwest::Body::wrap_stream(body.into_data_stream())),
        };
        let response = request
            .header("x-sendit-transfer", &self.offer.token)
            .timeout(Duration::from_secs(50))
            .send()
            .await
            .map_err(|_| {
                ApiError::unavailable("Connection interrupted. Check the other device and retry.")
            })?;
        let status = response.status();
        let bytes = small_response(response).await?;
        if !status.is_success() {
            let reason = serde_json::from_slice::<ApiError>(&bytes)
                .map(|error| error.message)
                .unwrap_or_else(|_| "The receiving device could not process this transfer".into());
            return Err(ApiError {
                status,
                message: reason,
            });
        }
        let progress = serde_json::from_slice::<Progress>(&bytes).map_err(ApiError::internal)?;
        if progress.offset > self.offer.item.size
            || !progress.speed.is_finite()
            || progress.speed < 0.0
        {
            return Err(ApiError::bad("Invalid progress from the receiving device"));
        }
        let mut data = self.data.lock().await;
        if data.progress.phase == Phase::Complete {
            return Ok(data.progress.clone());
        }
        let changed =
            data.progress.offset != progress.offset || data.progress.phase != progress.phase;
        data.progress = progress.clone();
        if progress.phase == Phase::Complete {
            self.remember(state, &data).await;
        }
        if changed {
            state.changed();
        }
        Ok(progress)
    }
}

pub enum RelayAction {
    Offer,
    Status,
    Chunk {
        offset: u64,
        length: u64,
        checksum: String,
        body: Body,
    },
}

async fn small_response(mut response: reqwest::Response) -> ApiResult<Vec<u8>> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(ApiError::internal)? {
        if bytes.len() + chunk.len() > 32 * 1024 {
            return Err(ApiError::bad("Unexpected response from the receiver"));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

async fn stream_chunk(
    file: &mut tokio::fs::File,
    mut body: Body,
    length: u64,
    checksum: &str,
    digest: &mut Sha256,
) -> ApiResult<()> {
    use http_body_util::BodyExt;

    let mut written = 0_u64;
    let mut chunk_digest = Sha256::new();
    while let Some(frame) = body.frame().await {
        if let Ok(bytes) = frame
            .map_err(|_| ApiError::conflict("Connection interrupted"))?
            .into_data()
        {
            written = written.saturating_add(bytes.len() as u64);
            if written > length {
                return Err(ApiError::bad("Chunk exceeds its declared size"));
            }
            file.write_all(&bytes).await.map_err(ApiError::internal)?;
            chunk_digest.update(&bytes);
            digest.update(&bytes);
        }
    }
    if written != length || hex::encode(chunk_digest.finalize()) != checksum {
        return Err(ApiError::conflict(
            "Chunk incomplete or corrupted. Retry to resume.",
        ));
    }
    Ok(())
}

async fn destination(base: &Path, relative: Option<&str>) -> ApiResult<PathBuf> {
    tokio::fs::create_dir_all(base)
        .await
        .map_err(ApiError::internal)?;
    let mut folder = base.canonicalize().map_err(ApiError::internal)?;
    if let Some(relative) = relative {
        let mut parts = relative.split('/').peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                break;
            }
            folder.push(portable(part));
            match tokio::fs::create_dir(&folder).await {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(ApiError::internal(error)),
            }
            let meta = tokio::fs::symlink_metadata(&folder)
                .await
                .map_err(ApiError::internal)?;
            if !meta.is_dir() || meta.file_type().is_symlink() {
                return Err(ApiError::conflict(
                    "A folder name conflicts with a local file",
                ));
            }
        }
    }
    Ok(folder)
}

fn store_file(data: &mut TransferData, directory: &Path, name: &str) -> ApiResult<()> {
    let mut temp = data
        .temp
        .take()
        .ok_or_else(|| ApiError::internal("Missing temporary file"))?;
    let (stem, extension) = name
        .rsplit_once('.')
        .filter(|(stem, _)| !stem.is_empty())
        .unwrap_or((name, ""));
    for index in 0..10_000 {
        let path = if index == 0 {
            directory.join(name)
        } else {
            let suffix = format!(" ({index})");
            let suffix_and_extension = if extension.is_empty() {
                suffix
            } else {
                format!("{suffix}.{extension}")
            };
            let mut budget = 255_usize.saturating_sub(suffix_and_extension.len());
            while budget < stem.len() && !stem.is_char_boundary(budget) {
                budget -= 1;
            }
            let stem = &stem[..stem.len().min(budget)];
            let suffix_and_extension = if suffix_and_extension.len() > 250 {
                format!(" ({index})")
            } else {
                suffix_and_extension
            };
            directory.join(format!("{stem}{suffix_and_extension}"))
        };
        match temp.persist_noclobber(&path) {
            Ok(()) => {
                data.path = Some(path);
                data.progress.phase = Phase::Complete;
                return Ok(());
            }
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => temp = error.path,
            Err(error) => {
                data.temp = Some(error.path);
                return Err(ApiError::internal(error.error));
            }
        }
    }
    data.temp = Some(temp);
    Err(ApiError {
        status: StatusCode::CONFLICT,
        message: "Too many files with this name in the receive folder".into(),
    })
}
