//! Remote control: a same-user named pipe served by the running Scribble, and an MCP stdio
//! server (`scribble.exe --mcp`) that forwards tool calls to that pipe. No network ports.

use serde_json::{json, Value};
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::os::windows::io::{FromRawHandle, RawHandle};
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
use windows::Win32::System::Pipes::*;

pub fn pipe_name() -> String {
    let user = std::env::var("USERNAME").unwrap_or_else(|_| "user".into());
    let safe: String = user.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    format!(r"\\.\pipe\scribble-ctl-{safe}")
}

/// Serves requests (one JSON line in, one JSON line out per connection) on a background thread.
pub fn serve(handler: impl Fn(Value) -> Value + Send + Sync + 'static) {
    let handler = std::sync::Arc::new(handler);
    std::thread::spawn(move || {
        let name: Vec<u16> = pipe_name().encode_utf16().chain([0]).collect();
        loop {
            let h = unsafe {
                CreateNamedPipeW(
                    PCWSTR(name.as_ptr()),
                    PIPE_ACCESS_DUPLEX,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    PIPE_UNLIMITED_INSTANCES,
                    64 * 1024,
                    64 * 1024,
                    0,
                    None,
                )
            };
            if h == INVALID_HANDLE_VALUE {
                crate::log("control pipe could not be created");
                return;
            }
            let ok = unsafe { ConnectNamedPipe(h, None).is_ok() || windows::Win32::Foundation::GetLastError() == windows::Win32::Foundation::ERROR_PIPE_CONNECTED };
            let file = unsafe { File::from_raw_handle(h.0 as RawHandle) };
            if !ok { continue; }
            let handler = handler.clone();
            std::thread::spawn(move || {
                let Ok(rd) = file.try_clone() else { return };
                let mut line = String::new();
                if BufReader::new(rd).read_line(&mut line).is_err() { return; }
                let reply = match serde_json::from_str::<Value>(line.trim()) {
                    Ok(req) => handler(req),
                    Err(e) => json!({"ok": false, "error": format!("bad request: {e}")}),
                };
                let mut f = file;
                let _ = writeln!(f, "{reply}");
                let _ = f.flush();
            });
        }
    });
}

fn launch_scribble() {
    use std::os::windows::process::CommandExt;
    if let Ok(exe) = std::env::current_exe() {
        use std::process::Stdio;
        // no inherited stdio: the MCP client must see EOF on our pipes when this server exits
        let _ = std::process::Command::new(exe)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x0000_0008 | 0x0000_0200)
            .spawn();
    }
}

/// Sends one request to the running Scribble (starting it if needed) and waits for the reply.
pub fn call(req: &Value) -> Result<Value, String> { call_with(req, true) }

/// Like `call`; with `launch` false it fails fast when Scribble is not running.
pub fn call_with(req: &Value, launch: bool) -> Result<Value, String> {
    let name = pipe_name();
    let deadline = Instant::now() + Duration::from_secs(if launch { 12 } else { 2 });
    let mut launched = false;
    let file = loop {
        match OpenOptions::new().read(true).write(true).open(&name) {
            Ok(f) => break f,
            Err(e) => {
                if launch && !launched && e.kind() == std::io::ErrorKind::NotFound {
                    launch_scribble();
                    launched = true;
                }
                if Instant::now() > deadline { return Err(format!("Scribble is not running and could not be started ({e})")); }
                std::thread::sleep(Duration::from_millis(250));
            }
        }
    };
    let mut w = file.try_clone().map_err(|e| e.to_string())?;
    writeln!(w, "{req}").map_err(|e| e.to_string())?;
    w.flush().map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(file).read_line(&mut line).map_err(|e| e.to_string())?;
    serde_json::from_str(line.trim()).map_err(|e| format!("bad reply: {e}"))
}

fn tools() -> Value {
    json!([
        {
            "name": "scribble_record",
            "description": "Record the user's voice or humming from the default microphone, then stop by itself once they go quiet. Use when the user says things like \"record a Scribble\", \"let me hum you an idea\" or \"record a Scribble to Claude\". Recording starts immediately with a high beep, so tell the user to start now. Blocks until the take ends (up to a few minutes), then returns the cleaned 48 kHz mono WAV path, its length and a quality verdict. The file is also placed on the clipboard (and pasted into the focused window if paste is true). Pass the returned path to whatever should analyze the audio.",
            "inputSchema": { "type": "object", "properties": {
                "silence_seconds": { "type": "number", "description": "Stop after this many seconds of quiet once the user has spoken. Default 2.5." },
                "wait_seconds": { "type": "number", "description": "Give up if nothing is heard within this many seconds. Default 10." },
                "max_seconds": { "type": "number", "description": "Hard limit for the take. Default 120, max 300." },
                "paste": { "type": "boolean", "description": "After saving, press Ctrl+V so the file is pasted into whichever window has focus (for example a chat box). Default false." }
            } }
        },
        {
            "name": "scribble_start",
            "description": "Start recording and return at once. Pair with scribble_stop. Set auto_stop to true to end the take when the user goes quiet (then read it with scribble_list).",
            "inputSchema": { "type": "object", "properties": { "auto_stop": { "type": "boolean" }, "silence_seconds": { "type": "number" } } }
        },
        {
            "name": "scribble_stop",
            "description": "Stop the current recording, clean it up, save it and return the file path and verdict.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "scribble_status",
            "description": "Whether Scribble is recording, the live input level, the hotkey and the output folder.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "scribble_list",
            "description": "List recent Scribbles, newest first, with file paths, lengths and verdicts.",
            "inputSchema": { "type": "object", "properties": { "count": { "type": "integer", "description": "How many to return. Default 10." } } }
        },
        {
            "name": "scribble_notes",
            "description": "Find the notes the user hummed or sang in a WAV file: note names (C4 = middle C), start times and lengths, plus a tempo guess. With no path it reads the latest Scribble. Every new Scribble already gets this analysis and a .mid file saved beside the WAV; use this for older takes or other WAV files.",
            "inputSchema": { "type": "object", "properties": {
                "path": { "type": "string", "description": "WAV file to analyze. Default: the latest Scribble." },
                "midi_out": { "type": "string", "description": "Also write a MIDI file to this path." }
            } }
        }
    ])
}

fn render(v: &Value) -> String {
    if v["ok"].as_bool() != Some(true) {
        return format!("Error: {}", v["error"].as_str().unwrap_or("unknown error"));
    }
    // notes found in a take: "Melody (about 96 bpm): E4:0.42 G4:0.40 ...  MIDI: path"
    let melody = || {
        let notes = v["melody"].as_str().unwrap_or("");
        if notes.is_empty() { return " No clear notes were found (speech, or too breathy to pitch).".to_string(); }
        let n = v["notes"].as_array().map(|a| a.len()).unwrap_or(0);
        let tempo = v["bpm"].as_f64().map(|b| format!(", about {b:.0} bpm")).unwrap_or_default();
        let mut s = format!(" Melody ({n} notes{tempo}; note:seconds): {notes}.");
        if let Some(m) = v["midi"].as_str() { s.push_str(&format!(" MIDI: {m}")); }
        s
    };
    if let (Some(p), true) = (v["path"].as_str(), v["seconds"].is_null()) {
        return format!("{p}:{}", melody());
    }
    if let Some(p) = v["path"].as_str() {
        let mut s = format!(
            "Saved {} ({:.1} s). {}.",
            p,
            v["seconds"].as_f64().unwrap_or(0.0),
            v["detail"].as_str().unwrap_or("")
        );
        if v["clipboard"].as_bool() == Some(true) { s.push_str(" The file is on the clipboard."); }
        if v["pasted"].as_bool() == Some(true) { s.push_str(" Pasted into the focused window."); }
        if v["heard_voice"].as_bool() == Some(false) { s.push_str(" No voice was detected before the wait ran out."); }
        if v.get("melody").is_some() { s.push_str(&melody()); }
        return s;
    }
    serde_json::to_string_pretty(v).unwrap_or_default()
}

fn handle(req: &Value) -> Option<Value> {
    let id = req.get("id").cloned();
    let method = req["method"].as_str().unwrap_or("");
    let ok = |result: Value| id.as_ref().map(|id| json!({"jsonrpc": "2.0", "id": id, "result": result}));
    match method {
        "initialize" => ok(json!({
            "protocolVersion": req["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "scribble", "version": env!("CARGO_PKG_VERSION") }
        })),
        "ping" => ok(json!({})),
        "tools/list" => ok(json!({ "tools": tools() })),
        "tools/call" => {
            let name = req["params"]["name"].as_str().unwrap_or("");
            let a = req["params"]["arguments"].clone();
            let cmd = match name {
                "scribble_record" => {
                    let mut c = json!({"cmd": "record"});
                    for k in ["silence_seconds", "wait_seconds", "max_seconds", "paste"] { if !a[k].is_null() { c[k] = a[k].clone(); } }
                    c
                }
                "scribble_start" => {
                    let mut c = json!({"cmd": "start", "auto_stop": a["auto_stop"].as_bool().unwrap_or(false)});
                    if !a["silence_seconds"].is_null() { c["silence_seconds"] = a["silence_seconds"].clone(); }
                    c
                }
                "scribble_stop" => json!({"cmd": "stop"}),
                "scribble_status" => json!({"cmd": "status"}),
                "scribble_list" => json!({"cmd": "list", "count": a["count"].as_u64().unwrap_or(10)}),
                "scribble_notes" => {
                    // analyzed here, in the MCP process; only the "latest" lookup needs the app
                    let path = match a["path"].as_str() {
                        Some(p) => Ok(p.to_string()),
                        None => call(&json!({"cmd": "list", "count": 1})).and_then(|r| {
                            r["scribbles"][0]["path"].as_str().map(String::from).ok_or_else(|| "no Scribbles yet".to_string())
                        }),
                    };
                    let reply = path
                        .and_then(|p| crate::notes_for(std::path::Path::new(&p), a["midi_out"].as_str().map(std::path::PathBuf::from)))
                        .unwrap_or_else(|e| json!({"ok": false, "error": e}));
                    let is_err = reply["ok"].as_bool() != Some(true);
                    return ok(json!({ "content": [{"type": "text", "text": render(&reply)}], "isError": is_err }));
                }
                _ => return id.as_ref().map(|id| json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32602, "message": format!("unknown tool {name}")}})),
            };
            let reply = call(&cmd).unwrap_or_else(|e| json!({"ok": false, "error": e}));
            let is_err = reply["ok"].as_bool() != Some(true);
            ok(json!({ "content": [{"type": "text", "text": render(&reply)}], "isError": is_err }))
        }
        m if m.starts_with("notifications/") => None,
        _ => id.as_ref().map(|id| json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "method not found"}})),
    }
}

/// MCP over stdio: one JSON-RPC message per line.
pub fn run_mcp() {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() { continue; }
        let Ok(req) = serde_json::from_str::<Value>(&line) else { continue };
        if let Some(resp) = handle(&req) {
            let _ = writeln!(out, "{resp}");
            let _ = out.flush();
        }
    }
}
