use crate::actions::read_proc_start_ticks;
use crate::types::ConnectionInfo;
use std::collections::HashMap;
use std::fs;
use std::net::{Ipv4Addr, Ipv6Addr};

pub fn sample_connections() -> Vec<ConnectionInfo> {
    let inode_map = build_socket_inode_map();
    let mut out = Vec::with_capacity(512);

    parse_proc_net("/proc/net/tcp", "TCP", false, &inode_map, &mut out);
    parse_proc_net("/proc/net/tcp6", "TCP6", true, &inode_map, &mut out);
    parse_proc_net("/proc/net/udp", "UDP", false, &inode_map, &mut out);
    parse_proc_net("/proc/net/udp6", "UDP6", true, &inode_map, &mut out);

    out.sort_by(|a, b| {
        let a_listen = a.state == "LISTEN" || a.state == "BOUND";
        let b_listen = b.state == "LISTEN" || b.state == "BOUND";
        b_listen
            .cmp(&a_listen)
            .then_with(|| a.local_port.cmp(&b.local_port))
            .then_with(|| a.protocol.cmp(&b.protocol))
            .then_with(|| a.inode.cmp(&b.inode))
    });
    out
}

fn build_socket_inode_map() -> HashMap<u64, Vec<(i32, u64, String)>> {
    let mut map: HashMap<u64, Vec<(i32, u64, String)>> = HashMap::new();
    let Ok(entries) = fs::read_dir("/proc") else {
        return map;
    };
    for e in entries.flatten() {
        let fname = e.file_name();
        let Some(s) = fname.to_str() else { continue };
        let Ok(pid) = s.parse::<i32>() else { continue };
        let pdir = e.path();
        let Ok(fds) = fs::read_dir(pdir.join("fd")) else {
            continue;
        };
        let mut comm: Option<String> = None;
        let mut start_ticks: Option<u64> = None;
        for fd in fds.flatten() {
            if let Ok(target) = fs::read_link(fd.path()) {
                let ts = target.to_string_lossy();
                if let Some(inner) = ts.strip_prefix("socket:[").and_then(|x| x.strip_suffix(']')) {
                    if let Ok(inode) = inner.parse::<u64>() {
                        let name = comm.get_or_insert_with(|| {
                            fs::read_to_string(pdir.join("comm"))
                                .unwrap_or_default()
                                .trim()
                                .to_string()
                        });
                        let st = *start_ticks
                            .get_or_insert_with(|| read_proc_start_ticks(pid).unwrap_or(0));
                        let owners = map.entry(inode).or_default();
                        if !owners.iter().any(|(p, _, _)| *p == pid) {
                            owners.push((pid, st, name.clone()));
                        }
                    }
                }
            }
        }
    }
    map
}

fn parse_proc_net(
    path: &str,
    proto: &str,
    ipv6: bool,
    inode_map: &HashMap<u64, Vec<(i32, u64, String)>>,
    out: &mut Vec<ConnectionInfo>,
) {
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    let is_udp = proto.starts_with("UDP");
    for line in text.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 10 {
            continue;
        }
        let (local_addr, local_port) = parse_addr_port(cols[1], ipv6);
        let (remote_addr, remote_port) = parse_addr_port(cols[2], ipv6);
        let state = decode_socket_state(cols[3], is_udp);
        let inode = cols[9].parse::<u64>().unwrap_or(0);
        let (pid, start_ticks, process_name, extra_owners) = match inode_map.get(&inode) {
            Some(owners) if !owners.is_empty() => (
                Some(owners[0].0),
                Some(owners[0].1),
                owners[0].2.clone(),
                owners.len().saturating_sub(1),
            ),
            _ => (None, None, "Other user / root".to_string(), 0),
        };

        out.push(ConnectionInfo {
            protocol: proto.to_string(),
            local_addr,
            local_port,
            remote_addr,
            remote_port,
            is_ipv6: ipv6,
            state,
            pid,
            start_ticks,
            process_name,
            extra_owners,
            inode,
        });
    }
}

fn parse_addr_port(raw: &str, ipv6: bool) -> (String, u16) {
    let Some((ip_hex, port_hex)) = raw.split_once(':') else {
        return ("0.0.0.0".to_string(), 0);
    };
    let port = u16::from_str_radix(port_hex, 16).unwrap_or(0);
    if !ipv6 {
        let v = u32::from_str_radix(ip_hex, 16).unwrap_or(0);
        let addr = Ipv4Addr::from(u32::from_be(v));
        (addr.to_string(), port)
    } else if ip_hex.len() == 32 {
        let mut bytes = [0u8; 16];
        for chunk in 0..4 {
            let word = u32::from_str_radix(&ip_hex[chunk * 8..(chunk + 1) * 8], 16).unwrap_or(0);
            let b = word.to_le_bytes();
            bytes[chunk * 4] = b[0];
            bytes[chunk * 4 + 1] = b[1];
            bytes[chunk * 4 + 2] = b[2];
            bytes[chunk * 4 + 3] = b[3];
        }
        (Ipv6Addr::from(bytes).to_string(), port)
    } else {
        ("::".to_string(), port)
    }
}

fn decode_socket_state(hex: &str, is_udp: bool) -> String {
    if is_udp {
        return match hex {
            "01" => "ESTABLISHED",
            "07" => "BOUND",
            _ => "OPEN",
        }
        .to_string();
    }
    match hex {
        "01" => "ESTABLISHED",
        "02" => "SYN_SENT",
        "03" => "SYN_RECV",
        "04" => "FIN_WAIT1",
        "05" => "FIN_WAIT2",
        "06" => "TIME_WAIT",
        "07" => "CLOSE",
        "08" => "CLOSE_WAIT",
        "09" => "LAST_ACK",
        "0A" => "LISTEN",
        "0B" => "CLOSING",
        _ => "UNKNOWN",
    }
    .to_string()
}

pub fn format_endpoint(addr: &str, port: u16, is_ipv6: bool) -> String {
    if port == 0 && (addr == "0.0.0.0" || addr == "::") {
        return "*".to_string();
    }
    if is_ipv6 {
        format!("[{addr}]:{port}")
    } else {
        format!("{addr}:{port}")
    }
}
