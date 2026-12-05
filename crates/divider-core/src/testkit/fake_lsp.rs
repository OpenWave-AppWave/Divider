//! A scripted fake language server for tests (spec 016 T011): a test
//! binary started with `ARG` as its first argument runs it instead of its
//! tests (`fake_lsp_hook!` installs the check before `main`, so the test
//! harness prints nothing on the server's stdout). The script is
//! `.fake-lsp.json` in the working directory (the server's root).

use std::ffi::{CStr, c_char, c_int};
use std::io::{BufRead, BufReader, Write};

use serde::Deserialize;
use serde_json::{Value, json};

/// The first argument that turns a test binary into the fake server.
pub const ARG: &str = "__divider_fake_lsp__";
pub const SCRIPT: &str = ".fake-lsp.json";

#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct Script {
    pub capabilities: Value,
    pub position_encoding: Option<String>,
    /// Publish one diagnostic per didOpen/didChange.
    pub diagnostics: bool,
    /// Send `$/progress` begin after `initialized`.
    pub progress: bool,
    /// Exit with status 3 after this many messages.
    pub crash_after: Option<usize>,
    /// Neither answer `shutdown` nor exit on `exit`.
    pub ignore_shutdown: bool,
    /// Start a child process (`sleep 600`) and write its pid to `child.pid`.
    pub spawn_child: bool,
    /// Append every received message to this file (JSON lines).
    pub record: Option<String>,
    /// Written to stderr at start.
    pub stderr: Option<String>,
    pub fail_init: bool,
    /// On `workspace/executeCommand`, send `workspace/applyEdit` first.
    pub apply_edit_on_command: bool,
    /// Ask `workspace/configuration` for this section after `initialized`.
    pub configuration: Option<String>,
    /// Put into diagnostics, hover results and completion labels.
    pub marker: String,
    /// Requests with these methods are never answered (to test cancelling).
    pub hold: Vec<String>,
}

impl Default for Script {
    fn default() -> Self {
        Script {
            capabilities: json!({"textDocumentSync": 2, "completionProvider": {}, "hoverProvider": true}),
            position_encoding: None,
            diagnostics: false,
            progress: false,
            crash_after: None,
            ignore_shutdown: false,
            spawn_child: false,
            record: None,
            stderr: None,
            fail_init: false,
            apply_edit_on_command: false,
            configuration: None,
            marker: String::new(),
            hold: Vec::new(),
        }
    }
}

/// Runs the fake server when the process was started with `ARG`; for a
/// `.init_array` entry (`fake_lsp_hook!`).
///
/// # Safety
/// Called by the C runtime with valid `argc`/`argv`.
pub unsafe extern "C" fn init_hook(
    argc: c_int,
    argv: *const *const c_char,
    _env: *const *const c_char,
) {
    if argc < 2 || argv.is_null() {
        return;
    }
    // SAFETY: the C runtime passes `argc` valid NUL-terminated strings.
    let first = unsafe {
        let p = *argv.add(1);
        if p.is_null() {
            return;
        }
        CStr::from_ptr(p)
    };
    if first.to_bytes() == ARG.as_bytes() {
        run();
        std::process::exit(0);
    }
}

/// Installs `init_hook` in a test binary (Linux).
#[macro_export]
macro_rules! fake_lsp_hook {
    () => {
        #[cfg(target_os = "linux")]
        #[used]
        #[unsafe(link_section = ".init_array")]
        static FAKE_LSP_HOOK: unsafe extern "C" fn(
            std::ffi::c_int,
            *const *const std::ffi::c_char,
            *const *const std::ffi::c_char,
        ) = $crate::testkit::fake_lsp::init_hook;
    };
}

fn read_message(r: &mut impl BufRead) -> Option<Value> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':')
            && k.eq_ignore_ascii_case("content-length")
        {
            length = v.trim().parse::<usize>().ok();
        }
    }
    let mut body = vec![0; length?];
    r.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

fn send(out: &mut impl Write, v: &Value) {
    let body = serde_json::to_vec(v).expect("serializes");
    let _ = write!(out, "Content-Length: {}\r\n\r\n", body.len());
    let _ = out.write_all(&body);
    let _ = out.flush();
}

fn run() {
    let script: Script = std::fs::read(SCRIPT)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    if let Some(e) = &script.stderr {
        eprintln!("{e}");
    }
    let mut input = BufReader::new(std::io::stdin().lock());
    let mut out = std::io::stdout().lock();
    let mut record = script.record.as_ref().and_then(|p| {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(p)
            .ok()
    });
    let mut count = 0;
    while let Some(msg) = read_message(&mut input) {
        count += 1;
        if let Some(f) = record.as_mut() {
            let _ = writeln!(f, "{msg}");
        }
        if script.crash_after == Some(count) {
            std::process::exit(3);
        }
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let id = msg.get("id").cloned();
        match (method, id) {
            ("initialize", Some(id)) => {
                if script.fail_init {
                    send(
                        &mut out,
                        &json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32603, "message": "no"}}),
                    );
                    continue;
                }
                let mut caps = script.capabilities.clone();
                if let Some(e) = &script.position_encoding {
                    caps["positionEncoding"] = json!(e);
                }
                send(
                    &mut out,
                    &json!({"jsonrpc": "2.0", "id": id, "result": {
                        "capabilities": caps, "serverInfo": {"name": "fake-lsp", "version": "1"}
                    }}),
                );
            }
            ("shutdown", Some(id)) => {
                if !script.ignore_shutdown {
                    send(
                        &mut out,
                        &json!({"jsonrpc": "2.0", "id": id, "result": null}),
                    );
                }
            }
            ("exit", None) => {
                if !script.ignore_shutdown {
                    std::process::exit(0);
                }
            }
            ("initialized", None) => {
                if script.progress {
                    send(
                        &mut out,
                        &json!({"jsonrpc": "2.0", "method": "$/progress", "params": {
                            "token": "index", "value": {"kind": "begin", "title": "Indexing", "percentage": 0}
                        }}),
                    );
                }
                if let Some(section) = &script.configuration {
                    send(
                        &mut out,
                        &json!({"jsonrpc": "2.0", "id": "cfg-1", "method": "workspace/configuration",
                            "params": {"items": [{"section": section}]}}),
                    );
                }
                if script.spawn_child
                    && let Ok(child) = std::process::Command::new("sleep").arg("600").spawn()
                {
                    let _ = std::fs::write("child.pid", child.id().to_string());
                }
            }
            ("textDocument/didOpen" | "textDocument/didChange", None) if script.diagnostics => {
                let uri = msg
                    .pointer("/params/textDocument/uri")
                    .cloned()
                    .unwrap_or_default();
                let version = msg
                    .pointer("/params/textDocument/version")
                    .cloned()
                    .unwrap_or_default();
                send(
                    &mut out,
                    &json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {
                        "uri": uri, "version": version, "diagnostics": [{
                            "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}},
                            "severity": 1, "message": format!("diag v{version} {}", script.marker)
                        }]
                    }}),
                );
            }
            ("workspace/executeCommand", Some(id)) if script.apply_edit_on_command => {
                send(
                    &mut out,
                    &json!({"jsonrpc": "2.0", "id": "edit-1", "method": "workspace/applyEdit",
                        "params": {"edit": {"changes": {}}}}),
                );
                send(
                    &mut out,
                    &json!({"jsonrpc": "2.0", "id": id, "result": null}),
                );
            }
            (m, Some(_)) if script.hold.iter().any(|h| h == m) => {}
            (m, Some(id)) if !m.is_empty() => {
                send(
                    &mut out,
                    &json!({"jsonrpc": "2.0", "id": id, "result": {
                        "method": m, "params": msg.get("params"), "marker": script.marker
                    }}),
                );
            }
            _ => {}
        }
    }
}
