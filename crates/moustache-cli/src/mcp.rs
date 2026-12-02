//! Minimal Model Context Protocol server over stdio (JSON-RPC 2.0, one JSON
//! message per line). Only results go to stdout; nothing else is printed there.
//!
//! Tools: `inspect_audio`, `transcribe_file`, `search_transcripts`,
//! `list_meetings`, `get_meeting`, `get_status`.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use core_meetings::{FileImportRequest, ImportMode, SttModelChoice};
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};

use crate::app::Backend;
use crate::format;

/// Protocol versions this server speaks, newest first.
pub const PROTOCOL_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

fn tools() -> Value {
    json!([
        {
            "name": "inspect_audio",
            "description": "Audio quality of a local audio or video file: duration, codec, sample rate, channels, RMS and peak level (dBFS), clipped samples (%), share of the recording with sound (%) and plain-language warnings.",
            "inputSchema": {
                "type": "object",
                "properties": { "path": { "type": "string", "description": "Absolute path to the file." } },
                "required": ["path"]
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "transcribe_file",
            "description": "Transcribe a local audio or video file offline with Moustache. mode=meeting detects speakers (names of enrolled voices) and can write notes; mode=memo is faster for one speaker. Returns the transcript with timestamps and speakers.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Absolute path to the file." },
                    "mode": { "type": "string", "enum": ["meeting", "memo"], "default": "meeting" },
                    "model": { "type": "string", "enum": ["auto", "parakeet", "whisper"], "default": "auto" },
                    "language": { "type": "string", "description": "auto, or a code such as en, nl, pt, de, zh.", "default": "auto" },
                    "title": { "type": "string" },
                    "save": { "type": "boolean", "default": true, "description": "Save in Moustache Meetings." },
                    "summarize": { "type": "boolean", "default": false, "description": "Write AI meeting notes (slower)." },
                    "speakers": { "type": "integer", "minimum": 1, "description": "Optional known number of speakers in meeting mode." }
                },
                "required": ["path"]
            }
        },
        {
            "name": "search_transcripts",
            "description": "Full-text search over saved meeting transcripts, meeting notes and dictation history.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20 }
                },
                "required": ["query"]
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "list_meetings",
            "description": "Most recent meetings and imported recordings (id, title, date, length).",
            "inputSchema": {
                "type": "object",
                "properties": { "limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 20 } }
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "get_meeting",
            "description": "One meeting with notes, speakers and the full timestamped transcript.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "integer" },
                    "format": { "type": "string", "enum": ["md", "json"], "default": "md" }
                },
                "required": ["id"]
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "get_status",
            "description": "Moustache status: version, data folder, installed models, dictionary size, enrolled speaker names, AI notes provider.",
            "inputSchema": { "type": "object", "properties": {} },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "get_diagnostics",
            "description": "Sanitized diagnostic logs, latest crash/WER summary, and system/model health (never contains user transcripts or API keys).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tail": { "type": "integer", "minimum": 1, "maximum": 1000, "default": 150 }
                }
            },
            "annotations": { "readOnlyHint": true }
        }
    ])
}

fn text_result(text: String, structured: Option<Value>) -> Value {
    let mut r = json!({ "content": [{ "type": "text", "text": text }], "isError": false });
    if let Some(s) = structured {
        r["structuredContent"] = s;
    }
    r
}

fn tool_error(message: impl Into<String>) -> Value {
    json!({ "content": [{ "type": "text", "text": message.into() }], "isError": true })
}

fn arg_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

fn arg_u32(args: &Value, key: &str, default: u32, max: u32) -> u32 {
    args.get(key)
        .and_then(Value::as_u64)
        .map_or(default, |v| v.clamp(1, u64::from(max)) as u32)
}

/// Object results also go into `structuredContent`.
fn structured(v: Value) -> Option<Value> {
    v.is_object().then_some(v)
}

async fn call_tool(backend: &Backend, name: &str, args: &Value) -> Value {
    match name {
        "inspect_audio" => {
            let Some(path) = arg_str(args, "path") else {
                return tool_error("path is required");
            };
            let p = PathBuf::from(path);
            match tokio::task::block_in_place(|| backend.inspect(&p)) {
                Ok(r) => {
                    let v = serde_json::to_value(&r).unwrap_or(Value::Null);
                    text_result(
                        format!("{}\n\n{}", r.health_line(), format::to_json(&r)),
                        structured(v),
                    )
                }
                Err(e) => tool_error(e),
            }
        }
        "transcribe_file" => {
            let Some(path) = arg_str(args, "path") else {
                return tool_error("path is required");
            };
            let mode = match arg_str(args, "mode") {
                Some("memo") => ImportMode::Memo,
                _ => ImportMode::Meeting,
            };
            let model = match arg_str(args, "model") {
                Some("parakeet") => SttModelChoice::Parakeet,
                Some("whisper") => SttModelChoice::Whisper,
                _ => SttModelChoice::Auto,
            };
            let req = FileImportRequest {
                path: PathBuf::from(path),
                mode,
                model,
                language: arg_str(args, "language")
                    .map(str::to_lowercase)
                    .filter(|l| !l.is_empty() && l != "auto"),
                title: arg_str(args, "title").map(str::to_owned),
                save: args.get("save").and_then(Value::as_bool).unwrap_or(true),
                summarize: args
                    .get("summarize")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                num_speakers: args
                    .get("speakers")
                    .and_then(Value::as_i64)
                    .and_then(|n| i32::try_from(n).ok())
                    .filter(|n| *n > 0),
            };
            let cancel = AtomicBool::new(false);
            match backend.transcribe(&req, &cancel, &mut |_| {}).await {
                Ok(r) => {
                    let v = serde_json::to_value(&r).unwrap_or(Value::Null);
                    text_result(format::to_markdown(&r), structured(v))
                }
                Err(e) => tool_error(e.to_string()),
            }
        }
        "search_transcripts" => {
            let query = arg_str(args, "query").unwrap_or_default();
            match backend.search_all(query, arg_u32(args, "limit", 20, 100)) {
                Ok(r) => {
                    let v = serde_json::to_value(&r).unwrap_or(Value::Null);
                    text_result(format::to_json(&r), structured(v))
                }
                Err(e) => tool_error(e),
            }
        }
        "list_meetings" => match backend.list_meetings(arg_u32(args, "limit", 20, 200)) {
            Ok(items) => {
                let v = json!({ "meetings": items });
                text_result(format::to_json(&v), Some(v))
            }
            Err(e) => tool_error(e),
        },
        "get_meeting" => {
            let Some(id) = args.get("id").and_then(Value::as_i64) else {
                return tool_error("id is required");
            };
            match backend.meeting(id) {
                Ok(d) => {
                    let v = serde_json::to_value(&d).unwrap_or(Value::Null);
                    if arg_str(args, "format") == Some("json") {
                        text_result(format::to_json(&d), structured(v))
                    } else {
                        text_result(format::meeting_markdown(&d), structured(v))
                    }
                }
                Err(e) => tool_error(e),
            }
        }
        "get_status" => {
            let s = backend.status().await;
            let v = serde_json::to_value(&s).unwrap_or(Value::Null);
            text_result(format::to_json(&s), structured(v))
        }
        "get_diagnostics" => {
            let tail = arg_u32(args, "tail", 150, 1000) as usize;
            let diag = backend.diagnostics(tail);
            let status = backend.status().await;
            let payload = json!({ "diagnostics": diag, "status": status });
            text_result(format::to_json(&payload), Some(payload))
        }
        other => tool_error(format!("unknown tool: {other}")),
    }
}

fn response(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// Handles one JSON-RPC message. Returns `None` for notifications.
pub async fn handle(backend: &Backend, line: &str) -> Option<Value> {
    let msg: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(_) => return Some(error(Value::Null, -32700, "Parse error")),
    };
    let id = msg.get("id").cloned();
    let Some(method) = msg.get("method").and_then(Value::as_str) else {
        // A response from the client (we never send requests): ignore.
        return id.map(|i| error(i, -32600, "Invalid Request"));
    };
    let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));
    let id = id?; // notifications (initialized, cancelled, ...) get no reply
    Some(match method {
        "initialize" => {
            let asked = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(PROTOCOL_VERSIONS[0]);
            let version = if PROTOCOL_VERSIONS.contains(&asked) {
                asked
            } else {
                PROTOCOL_VERSIONS[0]
            };
            response(
                id,
                json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": { "name": "moustache", "title": "Moustache", "version": env!("CARGO_PKG_VERSION") },
                    "instructions": "Offline transcription and search of the user's recordings, meetings and dictation history with Moustache. Paths are local file paths."
                }),
            )
        }
        "ping" => response(id, json!({})),
        "tools/list" => response(id, json!({ "tools": tools() })),
        "tools/call" => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return Some(error(id, -32602, "Invalid params: name is required"));
            };
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            response(id, call_tool(backend, name, &args).await)
        }
        _ => error(id, -32601, "Method not found"),
    })
}

/// Serves until stdin closes.
pub async fn serve<R, W>(backend: &Backend, input: R, mut output: W) -> std::io::Result<()>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut lines = input.lines();
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        if let Some(reply) = handle(backend, &line).await {
            let mut text = serde_json::to_string(&reply).unwrap_or_default();
            text.push('\n');
            output.write_all(text.as_bytes()).await?;
            output.flush().await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    async fn stdio_round_trip_initialize_list_call() {
        let dir = tempfile::tempdir().expect("dir");
        let backend = Backend::open(dir.path().to_path_buf()).expect("backend");
        let fixture =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../core-audio/tests/fixtures/tone.ogg");
        let input = [
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"inspect_audio","arguments":{"path": fixture.display().to_string()}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"get_status","arguments":{}}}),
            json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"list_meetings","arguments":{"limit":5}}}),
            json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"get_meeting","arguments":{"id":999}}}),
            json!({"jsonrpc":"2.0","id":7,"method":"nope"}),
            json!({"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"get_diagnostics","arguments":{"tail":50}}}),
        ]
        .iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join("\n")
            + "\nnot json\n";
        let mut out = Vec::new();
        serve(&backend, std::io::Cursor::new(input.into_bytes()), &mut out)
            .await
            .expect("serve");
        let replies: Vec<Value> = String::from_utf8(out)
            .expect("utf8")
            .lines()
            .map(|l| serde_json::from_str(l).expect("every stdout line is JSON-RPC"))
            .collect();
        // 8 requests + 1 parse error; the notification gets no reply.
        assert_eq!(replies.len(), 9);
        assert_eq!(replies[0]["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(replies[0]["result"]["serverInfo"]["name"], "moustache");
        let names: Vec<&str> = replies[1]["result"]["tools"]
            .as_array()
            .expect("tools")
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert_eq!(
            names,
            [
                "inspect_audio",
                "transcribe_file",
                "search_transcripts",
                "list_meetings",
                "get_meeting",
                "get_status",
                "get_diagnostics"
            ]
        );
        assert_eq!(replies[2]["result"]["isError"], false);
        assert_eq!(replies[2]["result"]["structuredContent"]["codec"], "vorbis");
        assert_eq!(replies[3]["result"]["structuredContent"]["meetings"], 0);
        assert_eq!(
            replies[4]["result"]["structuredContent"]["meetings"],
            json!([])
        );
        assert_eq!(replies[5]["result"]["isError"], true);
        assert_eq!(replies[6]["error"]["code"], -32601);
        assert_eq!(replies[7]["result"]["isError"], false);
        assert!(replies[7]["result"]["structuredContent"]["diagnostics"]["logsDir"].is_string());
        assert_eq!(replies[8]["error"]["code"], -32700);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn transcribe_without_models_is_a_tool_error_not_a_crash() {
        let dir = tempfile::tempdir().expect("dir");
        let backend = Backend::open(dir.path().to_path_buf()).expect("backend");
        let fixture =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../core-audio/tests/fixtures/tone.wav");
        let msg = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"transcribe_file","arguments":{"path": fixture.display().to_string(),"mode":"meeting"}}});
        let reply = handle(&backend, &msg.to_string()).await.expect("reply");
        assert_eq!(reply["result"]["isError"], true);
        assert!(
            reply["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or_default()
                .contains("Meeting Notes Pack")
        );
    }
}
