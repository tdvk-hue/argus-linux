use crate::history::{downsample_history, load_history_range_hours};
use crate::TelemetryEngine;
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};

/// Built-in read-only MCP (Model Context Protocol) JSON-RPC 2.0 server over stdio.
/// Run `argus-linux --mcp` so Claude, Codex, Antigravity, or T3 Code can inspect
/// live processes, hardware sensors, connections, file usage, and 30-day history safely.
pub fn run_mcp_stdio() {
    let mut engine = TelemetryEngine::new();
    let _ = engine.sample();
    std::thread::sleep(std::time::Duration::from_millis(250));

    let stdin = io::stdin();
    let mut stdout = io::stdout();

    for line in stdin.lock().lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(trimmed) else {
            let err = json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32700, "message": "Parse error" }
            });
            let _ = writeln!(stdout, "{err}");
            let _ = stdout.flush();
            continue;
        };

        // Notifications have no id and expect no response
        let Some(id) = req.get("id").cloned() else {
            continue;
        };
        let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

        let resp = handle_rpc_request(&mut engine, id, method, &params);
        let _ = writeln!(stdout, "{resp}");
        let _ = stdout.flush();
    }
}

pub fn handle_rpc_request(
    engine: &mut TelemetryEngine,
    id: Value,
    method: &str,
    params: &Value,
) -> Value {
    match method {
        "initialize" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "protocolVersion": "2024-11-05",
                "capabilities": { "tools": {} },
                "serverInfo": {
                    "name": "argus-linux",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }
        }),
        "ping" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {}
        }),
        "tools/list" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "tools": [
                    {
                        "name": "get_system_summary",
                        "description": "Live CPU, memory, disk, network, GPU, and hardware summary of this Linux PC.",
                        "inputSchema": { "type": "object", "properties": {} }
                    },
                    {
                        "name": "list_processes",
                        "description": "List running Linux processes sorted by cpu, memory, disk, or gpu. Redacts command lines and paths by default.",
                        "inputSchema": {
                            "type": "object",
                            "properties": {
                                "sort": { "type": "string", "enum": ["cpu", "memory", "disk", "gpu"] },
                                "query": { "type": "string" },
                                "limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 25 },
                                "include_sensitive": { "type": "boolean", "default": false }
                            }
                        }
                    },
                    {
                        "name": "get_sensors",
                        "description": "Read all Linux hwmon temperatures, fan RPMs, power draw, voltages, and batteries.",
                        "inputSchema": { "type": "object", "properties": {} }
                    },
                    {
                        "name": "list_connections",
                        "description": "List active TCP/UDP connections and bound/listening ports with owning PIDs.",
                        "inputSchema": {
                            "type": "object",
                            "properties": {
                                "port": { "type": "integer", "minimum": 1, "maximum": 65535 },
                                "limit": { "type": "integer", "minimum": 1, "maximum": 300, "default": 100 }
                            }
                        }
                    },
                    {
                        "name": "find_file_locks",
                        "description": "Find which processes currently hold kernel locks or open handles on a given file or directory.",
                        "inputSchema": {
                            "type": "object",
                            "properties": {
                                "path": { "type": "string" }
                            },
                            "required": ["path"]
                        }
                    },
                    {
                        "name": "query_history",
                        "description": "Query recorded resource usage history and busiest processes over the last N hours (peak-preserved downsampling).",
                        "inputSchema": {
                            "type": "object",
                            "properties": {
                                "hours": { "type": "integer", "minimum": 1, "maximum": 720, "default": 24 },
                                "max_points": { "type": "integer", "minimum": 10, "maximum": 500, "default": 180 }
                            }
                        }
                    }
                ]
            }
        }),
        "tools/call" => {
            let result = handle_tool_call(engine, params);
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": result
            })
        }
        _ => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": -32601,
                "message": format!("Method not found: {method}")
            }
        }),
    }
}

fn tool_ok(payload: Value) -> Value {
    json!({
        "content": [
            {
                "type": "text",
                "text": serde_json::to_string_pretty(&payload).unwrap_or_default()
            }
        ],
        "isError": false
    })
}

fn tool_err(msg: &str) -> Value {
    json!({
        "content": [
            {
                "type": "text",
                "text": msg
            }
        ],
        "isError": true
    })
}

fn handle_tool_call(engine: &mut TelemetryEngine, params: &Value) -> Value {
    let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
    let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));

    match name {
        "get_system_summary" => {
            let snap = engine.sample();
            tool_ok(json!({
                "hostname": snap.hostname,
                "os": snap.os_name,
                "kernel": snap.kernel_version,
                "uptime_secs": snap.uptime_secs,
                "cpu_pct": snap.cpu.usage_pct,
                "cpu_freq_ghz": snap.cpu.freq_ghz,
                "cpu_temp_c": snap.cpu.temp_c,
                "memory_used_gb": snap.memory.used_bytes as f64 / (1024.0 * 1024.0 * 1024.0),
                "memory_total_gb": snap.memory.total_bytes as f64 / (1024.0 * 1024.0 * 1024.0),
                "memory_pct": snap.memory.usage_pct,
                "disk_read_bps": snap.total_disk_read_bps,
                "disk_write_bps": snap.total_disk_write_bps,
                "net_rx_bps": snap.total_net_rx_bps,
                "net_tx_bps": snap.total_net_tx_bps,
                "gpus": snap.gpus,
                "process_count": snap.processes.len(),
                "threads": snap.total_threads,
            }))
        }
        "list_processes" => {
            let snap = engine.sample();
            let sort = args.get("sort").and_then(|v| v.as_str()).unwrap_or("cpu");
            if !matches!(sort, "cpu" | "memory" | "disk" | "gpu") {
                return tool_err("Invalid sort field: expected one of cpu, memory, disk, gpu.");
            }
            let query = args
                .get("query")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_lowercase();
            let limit = args
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(25)
                .clamp(1, 200) as usize;
            let include_sensitive = args
                .get("include_sensitive")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);

            let mut procs = snap.processes;
            if !query.is_empty() {
                procs.retain(|p| {
                    p.name.to_lowercase().contains(&query)
                        || p.display_name.to_lowercase().contains(&query)
                        || p.pid.to_string() == query
                });
            }
            procs.sort_by(|a, b| match sort {
                "memory" => b.mem_rss_bytes.cmp(&a.mem_rss_bytes),
                "disk" => (b.disk_read_bps + b.disk_write_bps)
                    .partial_cmp(&(a.disk_read_bps + a.disk_write_bps))
                    .unwrap_or(std::cmp::Ordering::Equal),
                "gpu" => b
                    .gpu_pct
                    .partial_cmp(&a.gpu_pct)
                    .unwrap_or(std::cmp::Ordering::Equal),
                _ => b
                    .cpu_pct
                    .partial_cmp(&a.cpu_pct)
                    .unwrap_or(std::cmp::Ordering::Equal),
            });
            procs.truncate(limit);

            // Privacy by default: omit cmdline, exe_path, and username unless explicitly opted in!
            let safe_list: Vec<Value> = procs
                .into_iter()
                .map(|p| {
                    let mut obj = json!({
                        "pid": p.pid,
                        "ppid": p.ppid,
                        "name": p.name,
                        "display_name": p.display_name,
                        "state": p.state_label,
                        "cpu_pct": p.cpu_pct,
                        "mem_rss_bytes": p.mem_rss_bytes,
                        "disk_read_bps": p.disk_read_bps,
                        "disk_write_bps": p.disk_write_bps,
                        "gpu_pct": p.gpu_pct,
                        "gpu_vram_bytes": p.gpu_vram_bytes,
                        "threads": p.threads,
                        "nice": p.nice,
                        "badges": p.badges,
                    });
                    if include_sensitive {
                        obj["user"] = json!(p.user);
                        obj["exe_path"] = json!(p.exe_path);
                        obj["cmdline"] = json!(p.cmdline);
                    }
                    obj
                })
                .collect();
            tool_ok(json!(safe_list))
        }
        "get_sensors" => tool_ok(json!(crate::sensors::sample_sensors())),
        "list_connections" => {
            let mut conns = crate::connections::sample_connections();
            if let Some(port_val) = args.get("port") {
                let Some(port_u64) = port_val.as_u64().filter(|&p| (1..=65535).contains(&p)) else {
                    return tool_err("Invalid port: must be an integer between 1 and 65535.");
                };
                let port = port_u64 as u16;
                conns.retain(|c| c.local_port == port || c.remote_port == port);
            }
            let limit = args
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(100)
                .clamp(1, 300) as usize;
            conns.truncate(limit);
            tool_ok(json!(conns))
        }
        "find_file_locks" => {
            let Some(path) = args.get("path").and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()) else {
                return tool_err("Missing required 'path' argument.");
            };
            tool_ok(json!(crate::filelocks::find_file_locks(path)))
        }
        "query_history" => {
            let hours = args
                .get("hours")
                .and_then(|v| v.as_i64())
                .unwrap_or(24)
                .clamp(1, 720);
            let max_points = args
                .get("max_points")
                .and_then(|v| v.as_u64())
                .unwrap_or(180)
                .clamp(10, 500) as usize;
            let raw = load_history_range_hours(hours);
            let total_count = raw.len();
            let sampled = downsample_history(raw, max_points);
            tool_ok(json!({
                "hours": hours,
                "total_recorded_points": total_count,
                "returned_points": sampled.len(),
                "records": sampled
            }))
        }
        _ => tool_err(&format!("Unknown tool: {name}")),
    }
}
