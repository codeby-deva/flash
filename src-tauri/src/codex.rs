//! ChatGPT sign-in goes through Codex, OpenAI's own program, which OpenAI
//! allows open-source apps to use with a ChatGPT plan. Port of `app/codex.js`
//! and `app/connector.js`.
//!
//! - Flash fetches the pinned Codex release from npm and keeps it only if its
//!   SHA-512 matches. Only the program is taken out of the package.
//! - Codex runs as `codex app-server --stdio`, with its shell, web search
//!   and apps turned off. Flash's only tool is `desktop`, and every call goes
//!   through the same checks as any other AI.

pub use flash_core::chatgpt::models;
use flash_core::chatgpt::{extract, trusted_sign_in};
use serde_json::{json, Value};
use sha2::{Digest, Sha512};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{mpsc, oneshot};

const VERSION: &str = "0.178.0";
const PROGRAM: &str = "codex";

struct Build {
    target: &'static str,
    npm: &'static str,
    size: u64,
    sha512: &'static str,
}

fn build() -> Option<Build> {
    match std::env::consts::ARCH {
        "aarch64" if cfg!(target_os = "macos") => Some(Build {
            target: "aarch64-apple-darwin",
            npm: "darwin-arm64",
            size: 144_187_423,
            sha512: "q28a5045JXJ76XC+YkT/YdBg3Ua9VkycXxhK2YEO41FeTWoFA/Vypsd2xpfp6//+k8oQp9c+Enhkb0IesB0yQg==",
        }),
        "x86_64" if cfg!(target_os = "macos") => Some(Build {
            target: "x86_64-apple-darwin",
            npm: "darwin-x64",
            size: 155_586_237,
            sha512: "mJ/DMpC5UqlqcO44b0x50dNb674Ml4UZA44b5CmqqCm+PFcHUdQLkwprXF/moj+6H0MFapPKN4DX6eF3kE65sA==",
        }),
        _ => None,
    }
}

/// Where Flash keeps its own copy: `<app data>/connector/<version>/codex`.
pub fn own_path(folder: &Path) -> PathBuf {
    folder.join(VERSION).join(PROGRAM)
}

/// The Codex program to run, and the arguments that come before ours. A copy
/// the person installed themselves is used as it is.
pub fn command(folder: &Path) -> Result<(PathBuf, Vec<String>), String> {
    let own = own_path(folder);
    if own.is_file() {
        return Ok((own, vec![]));
    }
    let home = dirs::home_dir().unwrap_or_default();
    let mut folders = vec![
        home.join(".local/bin"),
        home.join(".codex/packages/standalone/current/bin"),
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/Applications/Codex.app/Contents/Resources"),
    ];
    if let Some(path) = std::env::var_os("PATH") {
        folders.extend(std::env::split_paths(&path));
    }
    for dir in folders {
        let file = dir.join(PROGRAM);
        if !file.is_file() {
            continue;
        }
        let real = std::fs::canonicalize(&file).unwrap_or(file.clone());
        if real.extension().is_some_and(|e| e == "js") {
            // An npm install: run its script with the Node next to it.
            let node = file.with_file_name("node");
            let node = if node.is_file() {
                node
            } else {
                PathBuf::from("node")
            };
            return Ok((node, vec![real.to_string_lossy().into_owned()]));
        }
        return Ok((file, vec![]));
    }
    Err("Sign in with ChatGPT in Settings first. Flash adds the Codex connector for you.".into())
}

fn download_error(kind: &str) -> String {
    match kind {
        "space" => "There isn’t enough free space for the ChatGPT connector.",
        "changed" => {
            "The ChatGPT connector didn’t arrive intact, so Flash threw it away. Try again."
        }
        _ => "The ChatGPT connector couldn’t be downloaded. Check your internet connection.",
    }
    .into()
}

/// Fetch and unpack the pinned Codex release, unless a copy is already there.
/// `progress` gets (bytes so far, total).
pub async fn install(
    folder: &Path,
    http: &reqwest::Client,
    progress: impl Fn(u64, u64),
) -> Result<PathBuf, String> {
    if command(folder).is_ok() {
        return Ok(own_path(folder));
    }
    let build = build().ok_or("ChatGPT sign-in needs a Mac in the Rust build of Flash.")?;
    let dir = folder.join(VERSION);
    std::fs::create_dir_all(&dir).map_err(|_| download_error("failed"))?;
    let archive = dir.join("connector.tgz");
    let part = dir.join("connector.tgz.part");
    let mut have = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    if have > build.size {
        let _ = std::fs::remove_file(&part);
        have = 0;
    }
    if have < build.size {
        let url = format!(
            "https://registry.npmjs.org/@openai/codex/-/codex-{VERSION}-{}.tgz",
            build.npm
        );
        let mut request = http.get(&url).timeout(Duration::from_secs(1800));
        if have > 0 {
            request = request.header("Range", format!("bytes={have}-"));
        }
        let mut response = request
            .send()
            .await
            .map_err(|_| download_error("stopped"))?;
        let status = response.status().as_u16();
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&part)
            .map_err(|_| download_error("failed"))?;
        if have > 0 && status == 200 {
            file.set_len(0).map_err(|_| download_error("failed"))?;
            have = 0;
        } else if status != if have > 0 { 206 } else { 200 } {
            return Err(download_error("failed"));
        }
        progress(have, build.size);
        loop {
            let chunk = tokio::time::timeout(Duration::from_secs(30), response.chunk())
                .await
                .map_err(|_| download_error("stopped"))?
                .map_err(|_| download_error("stopped"))?;
            let Some(chunk) = chunk else { break };
            have += chunk.len() as u64;
            if have > build.size {
                let _ = std::fs::remove_file(&part);
                return Err(download_error("changed"));
            }
            file.write_all(&chunk).map_err(|e| {
                download_error(if e.raw_os_error() == Some(28) {
                    "space"
                } else {
                    "failed"
                })
            })?;
            progress(have, build.size);
        }
        if have < build.size {
            return Err(download_error("stopped"));
        }
    }
    let part_path = part.clone();
    let digest = tokio::task::spawn_blocking(move || -> std::io::Result<String> {
        let mut hash = Sha512::new();
        let mut file = std::fs::File::open(part_path)?;
        std::io::copy(&mut file, &mut hash)?;
        use base64::Engine as _;
        Ok(base64::engine::general_purpose::STANDARD.encode(hash.finalize()))
    })
    .await
    .map_err(|_| download_error("failed"))?
    .map_err(|_| download_error("failed"))?;
    if digest != build.sha512 {
        let _ = std::fs::remove_file(&part);
        return Err(download_error("changed"));
    }
    std::fs::rename(&part, &archive).map_err(|_| download_error("failed"))?;
    let output = own_path(folder);
    let wanted = format!("package/vendor/{}/bin/{PROGRAM}", build.target);
    let (from, to) = (archive.clone(), output.clone());
    tokio::task::spawn_blocking(move || extract(&from, &wanted, &to))
        .await
        .map_err(|_| download_error("failed"))?
        .map_err(download_error)?;
    let _ = std::fs::remove_file(&archive);
    // Earlier versions are no longer used.
    if let Ok(entries) = std::fs::read_dir(folder) {
        for entry in entries.flatten() {
            if entry.file_name() != VERSION {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
    Ok(output)
}

/// A notification from Codex, or a request it wants answered.
pub struct Event {
    pub id: Option<Value>,
    pub method: String,
    pub params: Value,
}

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;

/// One running `codex app-server`.
pub struct Server {
    child: Mutex<Option<Child>>,
    stdin: tokio::sync::Mutex<Option<ChildStdin>>,
    pending: Pending,
    seq: AtomicU64,
    closed: Arc<AtomicBool>,
    pub events: tokio::sync::Mutex<mpsc::UnboundedReceiver<Event>>,
}

impl Server {
    pub fn start(folder: &Path) -> Result<Arc<Self>, String> {
        let (program, mut args) = command(folder)?;
        args.extend(
            [
                "app-server",
                "--stdio",
                "-c",
                "model_provider=\"openai\"",
                "-c",
                "web_search=\"disabled\"",
                "-c",
                "features.shell_tool=false",
                "-c",
                "features.apps=false",
            ]
            .map(String::from),
        );
        // Provider keys were already taken out of Flash's own environment, so
        // Codex never inherits them.
        let mut child = Command::new(program)
            .args(args)
            .current_dir(std::env::temp_dir())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| "Could not launch Codex. Check the connector in Settings.".to_string())?;
        let stdout = child.stdout.take().ok_or("Could not launch Codex.")?;
        let stdin = child.stdin.take();
        let pending: Pending = Arc::default();
        let closed = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::unbounded_channel();
        let server = Arc::new(Self {
            child: Mutex::new(Some(child)),
            stdin: tokio::sync::Mutex::new(stdin),
            pending: pending.clone(),
            seq: AtomicU64::new(0),
            closed: closed.clone(),
            events: tokio::sync::Mutex::new(rx),
        });
        let weak = Arc::downgrade(&server);
        tauri::async_runtime::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if !msg.is_object() {
                    continue;
                }
                if let Some(method) = msg["method"].as_str() {
                    let id = msg.get("id").filter(|v| !v.is_null()).cloned();
                    if id.is_some() && method != "item/tool/call" {
                        if let Some(server) = weak.upgrade() {
                            server
                                .send(json!({
                                    "id": id,
                                    "error": { "code": -32601, "message": "Unsupported request" },
                                }))
                                .await;
                        }
                        continue;
                    }
                    let _ = tx.send(Event {
                        id,
                        method: method.to_string(),
                        params: msg["params"].clone(),
                    });
                } else if let Some(id) = msg["id"].as_u64() {
                    if let Some(reply) = pending.lock().unwrap().remove(&id) {
                        let result = if msg.get("error").is_some_and(|e| !e.is_null()) {
                            Err(msg["error"]["message"]
                                .as_str()
                                .unwrap_or("Codex request failed.")
                                .to_string())
                        } else {
                            Ok(msg["result"].clone())
                        };
                        let _ = reply.send(result);
                    }
                }
            }
            closed.store(true, Ordering::SeqCst);
            for (_, reply) in pending.lock().unwrap().drain() {
                let _ = reply.send(Err("Codex stopped. Try again.".into()));
            }
        });
        Ok(server)
    }

    pub fn closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    pub async fn send(&self, msg: Value) {
        if self.closed() {
            return;
        }
        let mut stdin = self.stdin.lock().await;
        if let Some(pipe) = stdin.as_mut() {
            let line = format!("{msg}\n");
            if pipe.write_all(line.as_bytes()).await.is_err() {
                self.closed.store(true, Ordering::SeqCst);
            }
        }
    }

    pub async fn request(&self, method: &str, params: Value) -> Result<Value, String> {
        if self.closed() {
            return Err("Codex disconnected.".into());
        }
        let id = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, tx);
        self.send(json!({ "id": id, "method": method, "params": params }))
            .await;
        match tokio::time::timeout(Duration::from_secs(30), rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err("Codex disconnected.".into()),
            Err(_) => {
                self.pending.lock().unwrap().remove(&id);
                Err(format!("Codex timed out during {method}"))
            }
        }
    }

    /// Introduce Flash, then say whether a ChatGPT account is signed in.
    pub async fn account(&self, version: &str) -> Result<bool, String> {
        self.request(
            "initialize",
            json!({
                "clientInfo": { "name": "flash", "title": "Flash", "version": version },
                "capabilities": { "experimentalApi": true },
            }),
        )
        .await?;
        self.send(json!({ "method": "initialized", "params": {} }))
            .await;
        let res = self
            .request("account/read", json!({ "refreshToken": false }))
            .await?;
        Ok(res["account"]["type"] == "chatgpt")
    }

    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        if let Some(mut child) = self.child.lock().unwrap().take() {
            let _ = child.start_kill();
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.close();
    }
}

/// Sign in if asked, then list the plan's models. `open` shows the sign-in
/// page in the browser.
pub async fn account(
    folder: &Path,
    version: &str,
    login: bool,
    open: impl Fn(&str) -> Result<(), String>,
) -> Result<Vec<Value>, String> {
    let server = Server::start(folder)?;
    let list = |server: Arc<Server>| async move {
        let res = server.request("model/list", json!({})).await?;
        Ok::<_, String>(models(&res["data"]))
    };
    let result = async {
        if server.account(version).await? {
            return list(server.clone()).await;
        }
        if !login {
            return Ok(vec![]);
        }
        let started = server
            .request("account/login/start", json!({ "type": "chatgpt" }))
            .await?;
        let url = started["authUrl"].as_str().unwrap_or("");
        let login_id = started["loginId"].clone();
        if !trusted_sign_in(url) {
            return Err("Unexpected sign-in location.".into());
        }
        open(url)?;
        let mut events = server.events.lock().await;
        let wait = async {
            while let Some(event) = events.recv().await {
                if event.method == "account/login/completed" && event.params["loginId"] == login_id
                {
                    return if event.params["success"] == true {
                        Ok(())
                    } else {
                        Err("Sign-in was cancelled.".to_string())
                    };
                }
            }
            Err("Codex stopped. Try again.".to_string())
        };
        tokio::time::timeout(Duration::from_secs(180), wait)
            .await
            .map_err(|_| "Sign-in timed out. Try again.".to_string())??;
        drop(events);
        list(server.clone()).await
    }
    .await;
    server.close();
    result
}
