// SPDX-License-Identifier: GPL-3.0-only
//! Pure-UDP UWP-safe mDNS discovery for Moonlight/Sunshine/Apollo/Rubylight (`_nvstream._tcp.local`).
//! Avoids `mdns-sd` and `if-addrs` (`iphlpapi.dll`) so Xbox UWP links cleanly against `WindowsApp.lib`.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const MDNS_ADDR: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const MDNS_PORT: u16 = 5353;
const SERVICE_NAME: &str = "_nvstream._tcp.local";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveredHost {
    pub instance: String,
    pub address: IpAddr,
    pub port: u16,
}

pub struct MdnsBrowser {
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl MdnsBrowser {
    pub fn start(on_found: impl Fn(DiscoveredHost) + Send + 'static) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let worker = thread::Builder::new()
            .name("xjar-mdns".into())
            .spawn(move || run_browser(stop_bg, on_found))
            .ok();
        Self { stop, worker }
    }
}

impl Drop for MdnsBrowser {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
    }
}

fn run_browser(stop: Arc<AtomicBool>, on_found: impl Fn(DiscoveredHost)) {
    let Ok(socket) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) else {
        return;
    };
    let _ = socket.set_read_timeout(Some(Duration::from_millis(500)));
    let _ = socket.set_multicast_ttl_v4(255);
    let query = build_ptr_query(SERVICE_NAME);
    let target = SocketAddr::from((MDNS_ADDR, MDNS_PORT));
    let mut last_query = Instant::now() - Duration::from_secs(60);
    let mut buf = [0u8; 4096];

    while !stop.load(Ordering::Acquire) {
        if last_query.elapsed() >= Duration::from_secs(10) {
            let _ = socket.send_to(&query, target);
            last_query = Instant::now();
        }
        match socket.recv_from(&mut buf) {
            Ok((len, from)) => {
                for host in parse_response(&buf[..len], from.ip()) {
                    on_found(host);
                }
            }
            Err(_) => {}
        }
    }
}

/// Builds a standard RFC 6762 unicast-response (QU) PTR query for `_nvstream._tcp.local`.
pub fn build_ptr_query(service: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(64);
    // Header: ID=0, Flags=0, QDCOUNT=1, AN/NS/AR=0
    out.extend_from_slice(&[0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
    for label in service.split('.').filter(|s| !s.is_empty()) {
        out.push(label.len() as u8);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
    // QTYPE = PTR (12), QCLASS = IN (1) | QU bit (0x8000) so responders answer our ephemeral port.
    out.extend_from_slice(&12u16.to_be_bytes());
    out.extend_from_slice(&0x8001u16.to_be_bytes());
    out
}

/// Parses an mDNS response packet and extracts `_nvstream._tcp.local` hosts (PTR + SRV + A/AAAA).
pub fn parse_response(packet: &[u8], fallback_ip: IpAddr) -> Vec<DiscoveredHost> {
    if packet.len() < 12 {
        return Vec::new();
    }
    let flags = u16::from_be_bytes([packet[2], packet[3]]);
    if flags & 0x8000 == 0 {
        return Vec::new(); // Not a response.
    }
    let qdcount = u16::from_be_bytes([packet[4], packet[5]]) as usize;
    let ancount = u16::from_be_bytes([packet[6], packet[7]]) as usize;
    let nscount = u16::from_be_bytes([packet[8], packet[9]]) as usize;
    let arcount = u16::from_be_bytes([packet[10], packet[11]]) as usize;

    let mut pos = 12;
    for _ in 0..qdcount {
        let Some((_, next)) = read_name(packet, pos, 0) else {
            return Vec::new();
        };
        if next + 4 > packet.len() {
            return Vec::new();
        }
        pos = next + 4;
    }

    let mut ptr_instances: Vec<String> = Vec::new();
    let mut srvs: HashMap<String, (String, u16)> = HashMap::new();
    let mut addrs_v4: HashMap<String, Ipv4Addr> = HashMap::new();
    let mut addrs_v6: HashMap<String, Ipv6Addr> = HashMap::new();

    for _ in 0..(ancount + nscount + arcount) {
        let Some((name, next)) = read_name(packet, pos, 0) else {
            break;
        };
        if next + 10 > packet.len() {
            break;
        }
        let rtype = u16::from_be_bytes([packet[next], packet[next + 1]]);
        let rdlen = u16::from_be_bytes([packet[next + 8], packet[next + 9]]) as usize;
        let rdata = next + 10;
        if rdata + rdlen > packet.len() {
            break;
        }
        let key = name.to_ascii_lowercase();
        match rtype {
            12 => {
                // PTR
                if key == SERVICE_NAME
                    && let Some((target, _)) = read_name(packet, rdata, 0)
                {
                    ptr_instances.push(target);
                }
            }
            33 if rdlen >= 6 => {
                // SRV: priority(2), weight(2), port(2), target
                let port = u16::from_be_bytes([packet[rdata + 4], packet[rdata + 5]]);
                if let Some((target, _)) = read_name(packet, rdata + 6, 0) {
                    srvs.insert(key, (target.to_ascii_lowercase(), port));
                }
            }
            1 if rdlen == 4 => {
                // A
                let ip = Ipv4Addr::new(
                    packet[rdata],
                    packet[rdata + 1],
                    packet[rdata + 2],
                    packet[rdata + 3],
                );
                if !ip.is_loopback() && !ip.is_unspecified() {
                    addrs_v4.insert(key, ip);
                }
            }
            28 if rdlen == 16 => {
                // AAAA
                let mut octets = [0u8; 16];
                octets.copy_from_slice(&packet[rdata..rdata + 16]);
                let ip = Ipv6Addr::from(octets);
                if !ip.is_loopback() && !ip.is_unspecified() {
                    addrs_v6.insert(key, ip);
                }
            }
            _ => {}
        }
        pos = rdata + rdlen;
    }

    let mut out = Vec::new();
    for instance in ptr_instances {
        let lower = instance.to_ascii_lowercase();
        let (target_host, port) = srvs
            .get(&lower)
            .cloned()
            .unwrap_or_else(|| (String::new(), 47989));
        let ip = addrs_v4
            .get(&target_host)
            .copied()
            .map(IpAddr::V4)
            .or_else(|| addrs_v6.get(&target_host).copied().map(IpAddr::V6))
            .unwrap_or(fallback_ip);
        let display_name = instance
            .split('.')
            .next()
            .unwrap_or(&instance)
            .to_owned();
        out.push(DiscoveredHost {
            instance: display_name,
            address: ip,
            port: if port == 0 { 47989 } else { port },
        });
    }
    out
}

fn read_name(packet: &[u8], mut pos: usize, depth: u8) -> Option<(String, usize)> {
    if depth > 10 || pos >= packet.len() {
        return None;
    }
    let mut labels = Vec::new();
    loop {
        if pos >= packet.len() {
            return None;
        }
        let len = packet[pos];
        if len == 0 {
            return Some((labels.join("."), pos + 1));
        }
        if len & 0xC0 == 0xC0 {
            if pos + 1 >= packet.len() {
                return None;
            }
            let ptr = (((len & 0x3F) as usize) << 8) | (packet[pos + 1] as usize);
            let (rest, _) = read_name(packet, ptr, depth + 1)?;
            if !rest.is_empty() {
                labels.push(rest);
            }
            return Some((labels.join("."), pos + 2));
        }
        let end = pos + 1 + (len as usize);
        if end > packet.len() {
            return None;
        }
        let label = std::str::from_utf8(&packet[pos + 1..end]).ok()?;
        labels.push(label.to_owned());
        pos = end;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ptr_query_encodes_nvstream_service() {
        let q = build_ptr_query(SERVICE_NAME);
        assert!(q.len() > 20);
        assert_eq!(&q[12..22], b"\x09_nvstream");
    }

    #[test]
    fn parses_synthetic_mdns_response() {
        // Minimal mDNS response with PTR -> SRV -> A
        let mut p = Vec::new();
        p.extend_from_slice(&[0, 0, 0x84, 0x00, 0, 0, 0, 3, 0, 0, 0, 0]);
        let write_name = |buf: &mut Vec<u8>, s: &str| {
            for l in s.split('.') {
                buf.push(l.len() as u8);
                buf.extend_from_slice(l.as_bytes());
            }
            buf.push(0);
        };
        // PTR
        write_name(&mut p, "_nvstream._tcp.local");
        p.extend_from_slice(&12u16.to_be_bytes());
        p.extend_from_slice(&1u16.to_be_bytes());
        p.extend_from_slice(&120u32.to_be_bytes());
        let mut rdata = Vec::new();
        write_name(&mut rdata, "GamingPC._nvstream._tcp.local");
        p.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
        p.extend_from_slice(&rdata);
        // SRV
        write_name(&mut p, "GamingPC._nvstream._tcp.local");
        p.extend_from_slice(&33u16.to_be_bytes());
        p.extend_from_slice(&1u16.to_be_bytes());
        p.extend_from_slice(&120u32.to_be_bytes());
        let mut srv = vec![0, 0, 0, 0];
        srv.extend_from_slice(&47989u16.to_be_bytes());
        write_name(&mut srv, "gamingpc.local");
        p.extend_from_slice(&(srv.len() as u16).to_be_bytes());
        p.extend_from_slice(&srv);
        // A
        write_name(&mut p, "gamingpc.local");
        p.extend_from_slice(&1u16.to_be_bytes());
        p.extend_from_slice(&1u16.to_be_bytes());
        p.extend_from_slice(&120u32.to_be_bytes());
        p.extend_from_slice(&4u16.to_be_bytes());
        p.extend_from_slice(&[192, 168, 1, 42]);

        let found = parse_response(&p, IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)));
        assert_eq!(
            found,
            vec![DiscoveredHost {
                instance: "GamingPC".into(),
                address: IpAddr::V4(Ipv4Addr::new(192, 168, 1, 42)),
                port: 47989,
            }]
        );
    }
}
