//! LAN discovery over mDNS.
//!
//! Receivers advertise `_mwridrop._tcp.local`; senders browse for it. This is
//! a convenience layer only — `--to host:port` and the QR code must always
//! work without it, because multicast is exactly the thing that gets blocked
//! on guest Wi-Fi and by AP isolation.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};

use crate::error::{Error, Result};

/// Service type, with the trailing dot mDNS requires on the wire.
pub const SERVICE_TYPE: &str = "_mwridrop._tcp.local.";

/// A receiver found on the network.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredPeer {
    pub name: String,
    pub hostname: String,
    pub addr: SocketAddr,
    pub platform: String,
    pub version: String,
}

/// Keeps the advertisement alive for as long as it is held.
pub struct Advertiser {
    daemon: ServiceDaemon,
    fullname: String,
}

impl std::fmt::Debug for Advertiser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Advertiser")
            .field("fullname", &self.fullname)
            .finish()
    }
}

impl Advertiser {
    /// Stop advertising. Called explicitly rather than relying on `Drop`,
    /// because a shutdown that blocks is a poor thing to do in a destructor.
    pub fn shutdown(self) {
        let _ = self.daemon.unregister(&self.fullname);
        let _ = self.daemon.shutdown();
    }

    pub fn fullname(&self) -> &str {
        &self.fullname
    }
}

/// Advertise this receiver on the local network.
pub fn advertise(port: u16, device_name: &str) -> Result<Advertiser> {
    let daemon = ServiceDaemon::new().map_err(|e| Error::Other(format!("mDNS daemon: {e}")))?;

    // A per-instance name keeps two receivers on one LAN distinguishable.
    let instance = format!(
        "{}-{}",
        sanitize_instance(device_name),
        hex::encode(rand::random::<[u8; 3]>())
    );

    let mut props: HashMap<String, String> = HashMap::new();
    props.insert("platform".into(), crate::platform_tag().into());
    props.insert("version".into(), crate::VERSION.into());
    props.insert(
        "proto".into(),
        format!("{}.{}", crate::PROTO_MAJOR, crate::PROTO_MINOR),
    );

    let info = ServiceInfo::new(
        SERVICE_TYPE,
        &instance,
        &format!("{}.local.", sanitize_instance(device_name)),
        (), // derive addresses from the interfaces
        port,
        props,
    )
    .map_err(|e| Error::Other(format!("mDNS ServiceInfo: {e}")))?;

    let fullname = info.get_fullname().to_string();
    daemon
        .register(info)
        .map_err(|e| Error::Other(format!("mDNS register: {e}")))?;

    Ok(Advertiser { daemon, fullname })
}

/// Instance names go into DNS labels; keep them boring.
fn sanitize_instance(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let s = s.trim_matches('-').to_string();
    if s.is_empty() {
        "mwri-drop".into()
    } else {
        s.chars().take(40).collect()
    }
}

/// Browse for receivers, returning everything found within `timeout`.
pub fn discover(timeout: Duration) -> Result<Vec<DiscoveredPeer>> {
    let daemon = ServiceDaemon::new().map_err(|e| Error::Other(format!("mDNS daemon: {e}")))?;
    let receiver = daemon
        .browse(SERVICE_TYPE)
        .map_err(|e| Error::Other(format!("mDNS browse: {e}")))?;

    let deadline = Instant::now() + timeout;
    let mut found: Vec<DiscoveredPeer> = Vec::new();

    loop {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let wait = deadline - now;

        match receiver.recv_timeout(wait) {
            Ok(ServiceEvent::ServiceResolved(info)) => {
                let port = info.get_port();
                // Prefer IPv4: it is what every LAN path supports, and what
                // the emulator/NAT cases are described in.
                let mut addrs: Vec<IpAddr> = info
                    .get_addresses_v4()
                    .iter()
                    .map(|a| IpAddr::V4(**a))
                    .collect();
                addrs.sort();
                if let Some(ip) = addrs.first().copied() {
                    let peer = DiscoveredPeer {
                        name: info.get_fullname().to_string(),
                        hostname: info.get_hostname().to_string(),
                        addr: SocketAddr::new(ip, port),
                        platform: info
                            .get_property_val_str("platform")
                            .unwrap_or("unknown")
                            .to_string(),
                        version: info
                            .get_property_val_str("version")
                            .unwrap_or("?")
                            .to_string(),
                    };
                    if !found
                        .iter()
                        .any(|p| p.addr == peer.addr && p.name == peer.name)
                    {
                        found.push(peer);
                    }
                }
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }

    let _ = daemon.shutdown();
    found.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(found)
}

/// Render a QR code as text blocks, for the receiver's terminal.
///
/// The payload is `mwridrop://<ip>:<port>?code=<code>`; the Android sender
/// scans it and needs no discovery at all.
pub fn qr_payload(addr: SocketAddr, code: &str) -> String {
    format!("mwridrop://{addr}?code={code}")
}

/// Parse a QR payload back into an address and code.
pub fn parse_qr_payload(s: &str) -> Result<(SocketAddr, String)> {
    let rest = s
        .strip_prefix("mwridrop://")
        .ok_or_else(|| Error::Protocol("QR payload must start with mwridrop://".into()))?;

    let (addr_part, query) = match rest.split_once('?') {
        Some((a, q)) => (a, q),
        None => return Err(Error::Protocol("QR payload missing ?code=".into())),
    };

    let addr: SocketAddr = addr_part
        .parse()
        .map_err(|_| Error::Protocol(format!("bad address in QR payload: {addr_part:?}")))?;

    let code = query
        .strip_prefix("code=")
        .ok_or_else(|| Error::Protocol("QR payload missing code=".into()))?
        .to_string();

    Ok((addr, code))
}

/// Render `text` as a scannable QR code using half-block characters.
pub fn qr_to_string(text: &str) -> Result<String> {
    let code = qrcode::QrCode::new(text.as_bytes())
        .map_err(|e| Error::Other(format!("QR encode failed: {e}")))?;
    let width = code.width();
    let modules = code.to_colors();

    let mut out = String::with_capacity((width + 2) * (width + 2) * 2);
    // Quiet zone, required for reliable scanning.
    let border = 2;
    for _ in 0..border {
        out.push_str(&"█".repeat((width + border * 2) * 2));
        out.push('\n');
    }

    for y in 0..width {
        out.push_str(&"█".repeat(border * 2));
        for x in 0..width {
            let dark = modules[y * width + x] == qrcode::Color::Dark;
            // Two columns per character, drawn with a full block for dark.
            out.push_str(if dark { "██" } else { "  " });
        }
        out.push_str(&"█".repeat(border * 2));
        out.push('\n');
    }

    for _ in 0..border {
        out.push_str(&"█".repeat((width + border * 2) * 2));
        out.push('\n');
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instance_names_are_dns_safe() {
        assert_eq!(sanitize_instance("DESKTOP-7F2A"), "DESKTOP-7F2A");
        assert_eq!(sanitize_instance("my laptop!"), "my-laptop");
        assert_eq!(sanitize_instance(""), "mwri-drop");
        assert_eq!(sanitize_instance("---"), "mwri-drop");
        assert!(sanitize_instance(&"x".repeat(100)).len() <= 40);
    }

    #[test]
    fn qr_payload_roundtrip() {
        let addr: SocketAddr = "192.168.1.42:47820".parse().unwrap();
        let p = qr_payload(addr, "123456");
        assert_eq!(p, "mwridrop://192.168.1.42:47820?code=123456");
        let (got_addr, got_code) = parse_qr_payload(&p).unwrap();
        assert_eq!(got_addr, addr);
        assert_eq!(got_code, "123456");
    }

    #[test]
    fn qr_payload_rejects_junk() {
        assert!(parse_qr_payload("https://example.com").is_err());
        assert!(parse_qr_payload("mwridrop://192.168.1.42:47820").is_err());
        assert!(parse_qr_payload("mwridrop://not-an-addr?code=1").is_err());
    }

    #[test]
    fn qr_renders_square_blocks() {
        let s = qr_to_string("mwridrop://10.0.0.2:1?code=000000").unwrap();
        let lines: Vec<&str> = s.lines().collect();
        assert!(lines.len() > 10);
        // Every line must be the same visual width.
        let w = lines[0].chars().count();
        assert!(lines.iter().all(|l| l.chars().count() == w));
    }
}
