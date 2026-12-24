use crate::types::{NetworkKind, NetworkSnapshot};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::time::Instant;

#[derive(Clone, Copy, Default)]
struct RawNet {
    rx_bytes: u64,
    tx_bytes: u64,
}

pub struct NetworkCollector {
    prev: HashMap<String, RawNet>,
    prev_instant: Instant,
}

impl NetworkCollector {
    pub fn new() -> Self {
        Self {
            prev: read_net_dev(),
            prev_instant: Instant::now(),
        }
    }

    pub fn summary(&self) -> Vec<String> {
        let mut out = Vec::new();
        let Ok(entries) = fs::read_dir("/sys/class/net") else {
            return out;
        };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let kind = classify_iface(&name);
            if matches!(kind, NetworkKind::Loopback | NetworkKind::Bridge)
                || name.starts_with("veth")
            {
                continue;
            }
            let up = read_operstate(&name, kind);
            if up || kind.is_physical() || kind == NetworkKind::Vpn {
                let speed = read_speed_mbps(&name)
                    .map(|s| format!(" · {s} Mbps"))
                    .unwrap_or_default();
                out.push(format!("{} ({name}){speed}", kind.label()));
            }
        }
        out.sort();
        out
    }

    pub fn sample(&mut self) -> (Vec<NetworkSnapshot>, f64, f64) {
        let now = Instant::now();
        let dt = now.duration_since(self.prev_instant).as_secs_f64().max(0.05);
        self.prev_instant = now;

        let cur = read_net_dev();
        let ip_map = read_ip_addresses();

        let mut names: Vec<_> = cur.keys().cloned().collect();
        names.sort();

        let mut out = Vec::new();
        let mut phys_rx = 0.0;
        let mut phys_tx = 0.0;
        let mut has_up_physical = false;

        for name in names {
            let kind = classify_iface(&name);
            if kind == NetworkKind::Loopback || name.starts_with("veth") {
                continue;
            }
            let c = cur[&name];
            let p = self.prev.get(&name).copied().unwrap_or(c);
            let rx_bps = c.rx_bytes.saturating_sub(p.rx_bytes) as f64 / dt;
            let tx_bps = c.tx_bytes.saturating_sub(p.tx_bytes) as f64 / dt;
            let is_up = read_operstate(&name, kind);

            // Count physical interfaces only so VPN/Tailscale overlays are NEVER double-counted!
            if is_up && kind.is_physical() {
                has_up_physical = true;
                phys_rx += rx_bps;
                phys_tx += tx_bps;
            }

            let (ipv4, ipv6) = ip_map.get(&name).cloned().unwrap_or_default();
            let mac = fs::read_to_string(format!("/sys/class/net/{name}/address"))
                .unwrap_or_default()
                .trim()
                .to_string();

            out.push(NetworkSnapshot {
                name: name.clone(),
                kind_enum: kind,
                kind: kind.label().to_string(),
                is_up,
                rx_bps,
                tx_bps,
                rx_total_bytes: c.rx_bytes,
                tx_total_bytes: c.tx_bytes,
                link_speed_mbps: read_speed_mbps(&name),
                ipv4,
                ipv6,
                mac,
            });
        }

        // Only fall back to VPN/Other interfaces if NO physical NIC is up (e.g., container/VM tunnel-only)
        let (total_rx, total_tx) = if has_up_physical {
            (phys_rx, phys_tx)
        } else {
            out.iter()
                .filter(|n| n.is_up && n.kind_enum != NetworkKind::Bridge)
                .fold((0.0, 0.0), |(r, t), n| (r + n.rx_bps, t + n.tx_bps))
        };

        self.prev = cur;
        (out, total_rx, total_tx)
    }
}

fn read_net_dev() -> HashMap<String, RawNet> {
    let mut map = HashMap::new();
    let text = fs::read_to_string("/proc/net/dev").unwrap_or_default();
    for line in text.lines().skip(2) {
        let Some((iface, rest)) = line.split_once(':') else {
            continue;
        };
        let cols: Vec<&str> = rest.split_whitespace().collect();
        if cols.len() < 10 {
            continue;
        }
        let rx_bytes = cols[0].parse().unwrap_or(0);
        let tx_bytes = cols[8].parse().unwrap_or(0);
        map.insert(iface.trim().to_string(), RawNet { rx_bytes, tx_bytes });
    }
    map
}

pub fn classify_iface(name: &str) -> NetworkKind {
    if name == "lo" {
        NetworkKind::Loopback
    } else if Path::new(&format!("/sys/class/net/{name}/wireless")).exists()
        || name.starts_with("wl")
    {
        NetworkKind::Wifi
    } else if name.starts_with("tailscale")
        || name.starts_with("wg")
        || name.starts_with("tun")
        || name.starts_with("tap")
        || name.starts_with("zt")
    {
        NetworkKind::Vpn
    } else if name.starts_with("en") || name.starts_with("eth") {
        NetworkKind::Ethernet
    } else if name.starts_with("br") || name.starts_with("virbr") || name.starts_with("docker") {
        NetworkKind::Bridge
    } else {
        NetworkKind::Other
    }
}

fn read_operstate(name: &str, kind: NetworkKind) -> bool {
    let s = fs::read_to_string(format!("/sys/class/net/{name}/operstate"))
        .unwrap_or_default()
        .trim()
        .to_string();
    s == "up" || (s == "unknown" && kind == NetworkKind::Vpn)
}

fn read_speed_mbps(name: &str) -> Option<u64> {
    let s = fs::read_to_string(format!("/sys/class/net/{name}/speed")).ok()?;
    let v = s.trim().parse::<i64>().ok()?;
    if v > 0 { Some(v as u64) } else { None }
}

fn read_ip_addresses() -> HashMap<String, (Vec<String>, Vec<String>)> {
    let mut map: HashMap<String, (Vec<String>, Vec<String>)> = HashMap::new();
    let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut ifap) } != 0 || ifap.is_null() {
        return map;
    }
    let mut cur = ifap;
    while !cur.is_null() {
        let ifa = unsafe { &*cur };
        if !ifa.ifa_name.is_null() && !ifa.ifa_addr.is_null() {
            let name = unsafe { std::ffi::CStr::from_ptr(ifa.ifa_name) }
                .to_string_lossy()
                .into_owned();
            let family = unsafe { (*ifa.ifa_addr).sa_family } as i32;
            if family == libc::AF_INET {
                let sa = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_in) };
                let ip = std::net::Ipv4Addr::from(u32::from_be(sa.sin_addr.s_addr)).to_string();
                map.entry(name).or_default().0.push(ip);
            } else if family == libc::AF_INET6 {
                let sa = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_in6) };
                let ip = std::net::Ipv6Addr::from(sa.sin6_addr.s6_addr).to_string();
                if !ip.starts_with("fe80:") {
                    map.entry(name).or_default().1.push(ip);
                }
            }
        }
        cur = ifa.ifa_next;
    }
    unsafe { libc::freeifaddrs(ifap) };
    map
}
