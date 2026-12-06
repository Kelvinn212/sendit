use std::{
    collections::HashMap,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4},
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::Result;
#[cfg(not(target_os = "ios"))]
use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use serde::{Deserialize, Serialize};
use socket2::{Domain, Protocol, Socket, Type};
use tokio::{net::UdpSocket, time::interval};

use crate::{
    crypto,
    state::{local_ips, AppState, Device, Nearby, PEER_TTL},
};

#[cfg(not(target_os = "ios"))]
const SERVICE: &str = "_sendit._tcp.local.";
const GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 53, 17);
const PORT: u16 = 53319;
const INTERVAL: Duration = Duration::from_secs(3);
const MDNS_REFRESH: Duration = Duration::from_secs(9);

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
struct Advertisement {
    device: Device,
    port: u16,
    fingerprint: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Beacon {
    offer: Advertisement,
    signature: String,
}

impl Beacon {
    async fn new(state: &AppState) -> Option<Self> {
        let tls = state.settings.read().await.tls;
        let offer = Advertisement {
            device: state.device().await,
            port: state.lan_port(tls),
            fingerprint: tls.then(|| state.fingerprint.clone()),
        };
        let signature = crypto::sign(&state.signing, &offer).ok()?;
        Some(Self { offer, signature })
    }

    fn properties(&self) -> [(&'static str, &str); 6] {
        let device = &self.offer.device;
        [
            ("id", device.id.as_str()),
            ("name", device.name.as_str()),
            ("os", device.platform.as_str()),
            ("pin", if device.pin { "1" } else { "0" }),
            ("tls", self.offer.fingerprint.as_deref().unwrap_or("")),
            ("sig", self.signature.as_str()),
        ]
    }

    fn from_properties(port: u16, property: impl Fn(&str) -> String) -> Self {
        let fingerprint = property("tls");
        Self {
            offer: Advertisement {
                port,
                device: Device {
                    id: property("id"),
                    name: property("name"),
                    platform: property("os"),
                    pin: property("pin") == "1",
                },
                fingerprint: (!fingerprint.is_empty()).then_some(fingerprint),
            },
            signature: property("sig"),
        }
    }

    async fn accept(self, state: &AppState, ip: Ipv4Addr) {
        let offer = self.offer;
        if offer.port == 0
            || ip.is_unspecified()
            || ip.is_multicast()
            || ip.is_broadcast()
            || offer.device.id == state.id
            || offer.device.name.chars().count() > 48
            || crypto::verify(&offer.device.id, &offer, &self.signature).is_err()
        {
            return;
        }
        state
            .update_peer(Nearby {
                device: offer.device,
                ip,
                port: offer.port,
                fingerprint: offer.fingerprint,
                seen: Instant::now(),
            })
            .await;
    }
}

pub fn start(state: Arc<AppState>) {
    let mdns_state = state.clone();
    tokio::spawn(async move {
        while let Err(error) = mdns(mdns_state.clone()).await {
            eprintln!("Sendit mDNS: {error}");
            tokio::time::sleep(Duration::from_secs(9)).await;
        }
    });
    let udp_state = state.clone();
    tokio::spawn(async move {
        while let Err(error) = multicast(udp_state.clone()).await {
            eprintln!("Sendit multicast: {error}");
            tokio::time::sleep(INTERVAL).await;
        }
    });
    tokio::spawn(async move {
        let mut timer = interval(INTERVAL);
        loop {
            timer.tick().await;
            let mut peers = state.nearby.write().await;
            let count = peers.len();
            peers.retain(|_, peer| peer.seen.elapsed() < PEER_TTL);
            if count != peers.len() {
                state.changed();
            }
        }
    });
}

#[cfg(not(target_os = "ios"))]
async fn mdns(state: Arc<AppState>) -> Result<()> {
    let daemon = ServiceDaemon::new()?;
    let mut receiver = daemon.browse(SERVICE)?;
    let mut last_offer = None;
    let mut timer = interval(INTERVAL);
    let mut next_browse = Instant::now() + MDNS_REFRESH;
    loop {
        tokio::select! {
            _ = timer.tick() => {
                let Some(beacon) = Beacon::new(&state).await else { continue };
                if last_offer.as_ref() != Some(&beacon.offer) {
                    let device = &beacon.offer.device;
                    let instance = format!("sendit-{}", &device.id[..16]);
                    let hostname = format!("{instance}.local.");
                    let offer = &beacon.offer;
                    let properties = beacon.properties();
                    let info = ServiceInfo::new(SERVICE, &instance, &hostname, "", offer.port, &properties[..])?
                        .enable_addr_auto();
                    daemon.register(info)?;
                    last_offer = Some(beacon.offer);
                }
                // A new browse refreshes cached resolutions and replaces its previous receiver.
                if Instant::now() >= next_browse {
                    receiver = daemon.browse(SERVICE)?;
                    next_browse = Instant::now() + MDNS_REFRESH;
                }
            }
            event = receiver.recv_async() => {
                match event? {
                    ServiceEvent::ServiceResolved(info) => {
                        let beacon = Beacon::from_properties(info.get_port(), |key| {
                            info.get_property_val_str(key).unwrap_or("").to_owned()
                        });
                        if let Some(ip) = info.get_addresses_v4().into_iter().min_by_key(|ip| (!ip.is_private(), ip.is_link_local(), *ip)) {
                            beacon.accept(&state, ip).await;
                        }
                    }
                    ServiceEvent::ServiceRemoved(_, fullname) => {
                        remove_service(&state, &fullname).await;
                    }
                    _ => {}
                }
            }
        }
    }
}

async fn remove_service(state: &AppState, name: &str) {
    let Some(prefix) = name
        .split('.')
        .next()
        .and_then(|name| name.strip_prefix("sendit-"))
    else {
        return;
    };
    let mut peers = state.nearby.write().await;
    let count = peers.len();
    peers.retain(|id, _| id.get(..16) != Some(prefix));
    if count != peers.len() {
        state.changed();
    }
}

#[cfg(target_os = "ios")]
async fn mdns(state: Arc<AppState>) -> Result<()> {
    use async_dnssd::{browse, register_extended, BrowsedFlags, RegisterData, TxtRecord};
    use futures_util::StreamExt;

    const SERVICE_TYPE: &str = "_sendit._tcp";
    let mut registration = None;
    let mut last_offer = None;
    let mut browser = browse(SERVICE_TYPE);
    let mut refresh = Instant::now() + MDNS_REFRESH;
    let mut timer = interval(INTERVAL);
    loop {
        tokio::select! {
            _ = timer.tick() => {
                let Some(beacon) = Beacon::new(&state).await else { continue };
                if last_offer.as_ref() != Some(&beacon.offer) {
                    let instance = format!("sendit-{}", &beacon.offer.device.id[..16]);
                    let mut txt = TxtRecord::new();
                    for (key, value) in beacon.properties() {
                        txt.set_value(key.as_bytes(), value.as_bytes())
                            .map_err(|error| anyhow::anyhow!("Invalid Bonjour metadata: {error:?}"))?;
                    }
                    drop(registration.take());
                    let pending = register_extended(SERVICE_TYPE, beacon.offer.port, RegisterData {
                        name: Some(&instance),
                        txt: txt.rdata(),
                        ..Default::default()
                    })?;
                    registration = Some(tokio::time::timeout(Duration::from_secs(8), pending).await??.0);
                    last_offer = Some(beacon.offer);
                }
                if Instant::now() >= refresh {
                    browser = browse(SERVICE_TYPE);
                    refresh = Instant::now() + MDNS_REFRESH;
                }
            }
            event = browser.next() => {
                let Some(event) = event else { anyhow::bail!("Bonjour browsing ended"); };
                let event = event?;
                if !event.flags.contains(BrowsedFlags::ADD) {
                    remove_service(&state, &event.service_name).await;
                    continue;
                }
                let state = state.clone();
                tokio::spawn(async move {
                    let _ = tokio::time::timeout(Duration::from_secs(5), resolve_bonjour(event, &state)).await;
                });
            }
        }
    }
}

#[cfg(target_os = "ios")]
async fn resolve_bonjour(service: async_dnssd::BrowseResult, state: &AppState) -> Result<()> {
    use async_dnssd::{ResolvedHostFlags, ScopedSocketAddr, TxtRecord};
    use futures_util::StreamExt;

    let Some(resolved) = service.resolve().next().await.transpose()? else {
        return Ok(());
    };
    let Some(txt) = TxtRecord::parse(&resolved.txt) else {
        return Ok(());
    };
    let beacon = Beacon::from_properties(resolved.port, |key| {
        txt.get(key.as_bytes())
            .flatten()
            .and_then(|value| std::str::from_utf8(value).ok())
            .unwrap_or("")
            .to_owned()
    });
    let mut addresses = resolved.resolve_socket_address();
    while let Some(address) = addresses.next().await {
        let address = address?;
        if let ScopedSocketAddr::V4 { address: ip, .. } = address.address {
            if address.flags.contains(ResolvedHostFlags::ADD) {
                beacon.accept(state, ip).await;
                break;
            }
        }
    }
    Ok(())
}

async fn multicast(state: Arc<AppState>) -> Result<()> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    #[cfg(unix)]
    socket.set_reuse_port(true)?;
    socket.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, PORT).into())?;
    socket.set_nonblocking(true)?;
    let socket = UdpSocket::from_std(socket.into())?;
    let mut senders = HashMap::new();
    let mut timer = interval(INTERVAL);
    let mut buf = [0_u8; 2048];
    loop {
        tokio::select! {
            _ = timer.tick() => {
                let ips = local_ips();
                senders.retain(|ip, _| {
                    if ips.contains(ip) { return true; }
                    let _ = socket.leave_multicast_v4(GROUP, *ip);
                    false
                });
                let Some(beacon) = Beacon::new(&state).await else { continue };
                let bytes = serde_json::to_vec(&beacon)?;
                for ip in ips {
                    if let std::collections::hash_map::Entry::Vacant(entry) = senders.entry(ip) {
                        let sender = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
                        if sender.set_multicast_if_v4(&ip).is_err()
                            || sender.set_multicast_ttl_v4(1).is_err()
                            || sender.set_nonblocking(true).is_err()
                            || socket.join_multicast_v4(GROUP, ip).is_err()
                        { continue; }
                        entry.insert(sender);
                    }
                    let _ = senders[&ip].send_to(&bytes, &SocketAddrV4::new(GROUP, PORT).into());
                }
            }
            result = socket.recv_from(&mut buf) => {
                let (size, address) = result?;
                if let SocketAddr::V4(address) = address {
                    if let Ok(beacon) = serde_json::from_slice::<Beacon>(&buf[..size]) {
                        beacon.accept(&state, *address.ip()).await;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{Settings, PEER_PORT};
    use std::sync::atomic::Ordering;

    fn node(dir: &std::path::Path, port: u16) -> Arc<AppState> {
        let settings = Settings {
            receive_dir: dir.join("received"),
            ..Settings::default()
        };
        std::fs::write(
            dir.join("settings.json"),
            serde_json::to_vec(&settings).unwrap(),
        )
        .unwrap();
        let state = AppState::new(dir.to_owned(), settings.receive_dir, String::new()).unwrap();
        state.http_port.store(port, Ordering::Relaxed);
        state
    }

    async fn wait_for_peer(node: &AppState, id: &str) -> Nearby {
        tokio::time::timeout(Duration::from_secs(12), async {
            loop {
                if let Some(peer) = node.nearby.read().await.get(id).cloned() {
                    return peer;
                }
                tokio::time::sleep(Duration::from_millis(150)).await;
            }
        })
        .await
        .expect("peer never appeared")
    }

    #[tokio::test]
    #[ignore = "requires a multicast-capable local network interface"]
    async fn mdns_discovers_a_peer_after_the_browser_refreshes() {
        assert!(!local_ips().is_empty(), "requires an active IPv4 interface");
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let browser = node(first.path(), PEER_PORT);
        let advertiser = node(second.path(), PEER_PORT + 3);

        let browse = tokio::spawn(mdns(browser.clone()));
        tokio::time::sleep(MDNS_REFRESH + Duration::from_secs(1)).await;
        let advertise = tokio::spawn(mdns(advertiser.clone()));
        let peer = wait_for_peer(&browser, &advertiser.id).await;
        assert_eq!(peer.port, PEER_PORT + 3);
        browse.abort();
        advertise.abort();
    }

    #[tokio::test]
    #[ignore = "requires a multicast-capable local network interface"]
    async fn udp_multicast_discovers_a_peer_without_mdns() {
        assert!(!local_ips().is_empty(), "requires an active IPv4 interface");
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let browser = node(first.path(), PEER_PORT);
        let advertiser = node(second.path(), PEER_PORT + 3);

        let browse = tokio::spawn(multicast(browser.clone()));
        let advertise = tokio::spawn(multicast(advertiser.clone()));
        let peer = wait_for_peer(&browser, &advertiser.id).await;
        assert_eq!(peer.port, PEER_PORT + 3);
        browse.abort();
        advertise.abort();
    }
}
