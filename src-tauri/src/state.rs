use std::{
    collections::{HashMap, HashSet},
    fs,
    net::{IpAddr, Ipv4Addr},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU16, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

use anyhow::{anyhow, bail, Result};
use ed25519_dalek::SigningKey;
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, Mutex, RwLock};
use uuid::Uuid;

use crate::{
    crypto,
    transfer::{Entry, History},
};

pub const PEER_PORT: u16 = 53317;
pub const PEER_TTL: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub pin: bool,
}

#[derive(Clone)]
pub struct Nearby {
    pub device: Device,
    pub ip: Ipv4Addr,
    pub port: u16,
    pub fingerprint: Option<String>,
    pub seen: Instant,
}

impl Nearby {
    pub fn url(&self) -> String {
        let scheme = if self.fingerprint.is_some() {
            "https"
        } else {
            "http"
        };
        format!("{scheme}://{}:{}", self.ip, self.port)
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Settings {
    pub alias: String,
    pub receive_dir: PathBuf,
    pub theme: String,
    pub background: bool,
    pub tls: bool,
    pub pin: Option<String>,
    pub trust_enabled: bool,
    pub trusted: HashSet<String>,
}

impl Default for Settings {
    fn default() -> Self {
        let alias = hostname::get()
            .ok()
            .map(|name| {
                name.to_string_lossy()
                    .split('.')
                    .next()
                    .unwrap_or("Sendit")
                    .to_owned()
            })
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "Sendit".into());
        Self {
            alias: alias.chars().take(48).collect(),
            receive_dir: PathBuf::default(),
            theme: "system".into(),
            background: false,
            tls: false,
            pin: None,
            trust_enabled: false,
            trusted: HashSet::new(),
        }
    }
}

impl Settings {
    pub fn validate(&self) -> Result<()> {
        if self.alias.trim().is_empty()
            || self.alias.chars().count() > 48
            || self.alias.chars().any(char::is_control)
        {
            bail!("Use a device name with 1–48 characters");
        }
        if !self.receive_dir.is_absolute() {
            bail!("Choose an absolute receive folder");
        }
        if !["system", "light", "dark"].contains(&self.theme.as_str()) {
            bail!("Unknown appearance");
        }
        if self
            .pin
            .as_ref()
            .is_some_and(|pin| pin.len() != 4 || !pin.bytes().all(|byte| byte.is_ascii_digit()))
        {
            bail!("Use exactly four digits for the PIN");
        }
        fs::create_dir_all(&self.receive_dir)?;
        Ok(())
    }
}

pub struct AppState {
    pub dir: PathBuf,
    pub signing: SigningKey,
    pub id: String,
    pub admin_key: String,
    pub http_port: AtomicU16,
    pub https_port: AtomicU16,
    pub fingerprint: String,
    pub settings: RwLock<Settings>,
    pub nearby: RwLock<HashMap<String, Nearby>>,
    pub entries: RwLock<HashMap<Uuid, Arc<Entry>>>,
    pub history: Mutex<Vec<History>>,
    pub attempts: Mutex<HashMap<IpAddr, (u8, Instant)>>,
    pub events: broadcast::Sender<()>,
}

impl AppState {
    pub fn new(dir: PathBuf, fallback: PathBuf, fingerprint: String) -> Result<Arc<Self>> {
        fs::create_dir_all(&dir)?;
        let identity = dir.join("identity");
        let signing = match fs::read_to_string(&identity) {
            Ok(data) => {
                let seed = hex::decode(data.trim())?
                    .try_into()
                    .map_err(|_| anyhow!("Invalid Sendit identity"))?;
                SigningKey::from_bytes(&seed)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let key = SigningKey::generate(&mut rand::rngs::OsRng);
                write_file(&identity, hex::encode(key.to_bytes()).as_bytes())?;
                key
            }
            Err(error) => return Err(error.into()),
        };
        let mut settings: Settings = load_json(&dir.join("settings.json"));
        if !settings.receive_dir.is_absolute() || fs::create_dir_all(&settings.receive_dir).is_err()
        {
            settings.receive_dir = fallback;
        }
        fs::create_dir_all(&settings.receive_dir)?;
        let history = load_json(&dir.join("history.json"));
        let (events, _) = broadcast::channel(128);
        Ok(Arc::new(Self {
            dir,
            id: hex::encode(signing.verifying_key().to_bytes()),
            signing,
            admin_key: crypto::secret(),
            http_port: AtomicU16::new(0),
            https_port: AtomicU16::new(0),
            fingerprint,
            settings: RwLock::new(settings),
            nearby: RwLock::new(HashMap::new()),
            entries: RwLock::new(HashMap::new()),
            history: Mutex::new(history),
            attempts: Mutex::new(HashMap::new()),
            events,
        }))
    }

    pub async fn device(&self) -> Device {
        let settings = self.settings.read().await;
        Device {
            id: self.id.clone(),
            name: settings.alias.clone(),
            platform: std::env::consts::OS.into(),
            pin: settings.pin.is_some(),
        }
    }

    pub fn changed(&self) {
        let _ = self.events.send(());
    }

    pub fn persist_settings(&self, settings: &Settings) -> Result<()> {
        write_file(
            &self.dir.join("settings.json"),
            &serde_json::to_vec_pretty(settings)?,
        )
    }

    pub async fn add_history(&self, item: History) -> Result<()> {
        let mut history = self.history.lock().await;
        history.retain(|entry| entry.id != item.id);
        history.insert(0, item);
        history.truncate(100);
        write_file(
            &self.dir.join("history.json"),
            &serde_json::to_vec(&*history)?,
        )
    }

    pub async fn update_peer(&self, peer: Nearby) {
        if peer.device.id == self.id {
            return;
        }
        let mut nearby = self.nearby.write().await;
        let changed = nearby.get(&peer.device.id).is_none_or(|old| {
            old.device != peer.device
                || old.ip != peer.ip
                || old.port != peer.port
                || old.fingerprint != peer.fingerprint
        });
        nearby.insert(peer.device.id.clone(), peer);
        drop(nearby);
        if changed {
            self.changed();
        }
    }

    pub fn lan_port(&self, tls: bool) -> u16 {
        if tls {
            &self.https_port
        } else {
            &self.http_port
        }
        .load(Ordering::Relaxed)
    }
}

pub fn local_ips() -> Vec<Ipv4Addr> {
    let mut addresses: Vec<_> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|interface| match interface.ip() {
            IpAddr::V4(ip)
                if !ip.is_loopback()
                    && !ip.is_unspecified()
                    && !interface.name.starts_with("utun") =>
            {
                Some(ip)
            }
            _ => None,
        })
        .collect();
    addresses.sort_by_key(|ip| (!ip.is_private(), ip.is_link_local(), *ip));
    addresses.dedup();
    addresses
}

fn load_json<T: serde::de::DeserializeOwned + Default>(path: &Path) -> T {
    fs::read(path)
        .ok()
        .and_then(|data| serde_json::from_slice(&data).ok())
        .unwrap_or_default()
}

fn write_file(path: &Path, data: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut temp = tempfile::NamedTempFile::new_in(
        path.parent()
            .ok_or_else(|| anyhow!("Missing data folder"))?,
    )?;
    temp.write_all(data)?;
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    Ok(())
}
