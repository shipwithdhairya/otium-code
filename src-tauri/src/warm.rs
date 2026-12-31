//! Claude Code kept open between the messages of a thread. Starting it loads every plugin and connector, which takes far
//! longer than the first words of an answer. Only a Claude that has finished its reply waits here, a few at a time, and it
//! is used again only when a new one would be started in exactly the same way.
use crate::util::*;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};
use tokio::task::JoinHandle;

/// Each one takes about half a gigabyte.
const MOST: usize = 2;
const IDLE: Duration = Duration::from_secs(10 * 60);
const FREE_MB: u64 = 1024;

/// A running agent and its streams.
pub struct Proc {
    pub child: Child,
    pub stdin: Option<ChildStdin>,
    pub lines: UnboundedReceiver<Vec<u8>>,
    pub err: Arc<Mutex<Vec<u8>>>,
    pub err_task: JoinHandle<()>,
    /// What it has cost since it was started: Claude reports the sum, not each message.
    pub spent: f64,
}
impl Proc {
    pub fn of(mut child: Child) -> Proc {
        let (tx, lines) = unbounded_channel();
        let mut out = BufReader::new(child.stdout.take().unwrap());
        tokio::spawn(async move {
            loop {
                let mut raw = vec![];
                match out.read_until(b'\n', &mut raw).await { Ok(0) | Err(_) => break, Ok(_) => {} }
                if tx.send(raw).is_err() { break; }
            }
        });
        let err = Arc::new(Mutex::new(vec![]));
        let (mut from, to) = (child.stderr.take().unwrap(), err.clone());
        let err_task = tokio::spawn(async move {
            let mut buf = [0u8; 8192];
            while let Ok(n) = from.read(&mut buf).await {
                if n == 0 { break; }
                let mut e = to.lock().unwrap();
                e.extend_from_slice(&buf[..n]);
                if e.len() > 400_000 { let cut = e.len() - 200_000; e.drain(..cut); }
            }
        });
        Proc { stdin: child.stdin.take(), child, lines, err, err_task, spent: 0.0 }
    }
    /// Lets it end by itself, as it does after its last message, and stops it if it doesn't.
    fn close(mut self) {
        drop(self.stdin.take());
        tokio::spawn(async move {
            if tokio::time::timeout(Duration::from_secs(10), self.child.wait()).await.is_err() { self.stop(); }
        });
    }
    /// Stops it now, with everything it started.
    pub fn stop(self) { if let Some(pid) = self.child.id() { crate::proc::kill_tree(pid); } }
    /// Nothing happened since its last reply: it runs, and hasn't started on something by itself.
    fn quiet(&mut self) -> bool {
        while let Ok(l) = self.lines.try_recv() {
            let kind = serde_json::from_slice::<Value>(&l).map(|j| s(&j, "type")).unwrap_or_default();
            if ["assistant", "user", "result"].contains(&kind.as_str()) { return false; }
        }
        !self.lines.is_closed() && matches!(self.child.try_wait(), Ok(None))
    }
}

struct Waiting { no: String, sig: String, session: String, asleep: i64, since: Duration, proc: Proc }
static WAITING: Mutex<Option<HashMap<String, Waiting>>> = Mutex::new(None);
fn with<T>(f: impl FnOnce(&mut HashMap<String, Waiting>) -> T) -> T {
    f(WAITING.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new))
}

/// The thread's open Claude, if it still fits. One that doesn't is closed.
pub fn take(thread: &str, sig: &str, session: Option<&str>) -> Option<Proc> {
    let mut w = with(|m| m.remove(thread))?;
    if w.sig == sig && Some(w.session.as_str()) == session && !crate::awake::slept(w.asleep) && w.proc.quiet() { return Some(w.proc); }
    w.proc.close();
    None
}

/// Keeps it for the thread's next message.
pub fn keep(thread: &str, sig: String, session: String, proc: Proc) {
    if free_mb() < FREE_MB { proc.close(); return; }
    let no = uid("");
    let w = Waiting { no: no.clone(), sig, session, asleep: crate::awake::asleep(), since: crate::awake::clock(), proc };
    let gone = with(|m| {
        let mut gone: Vec<Waiting> = m.insert(thread.to_string(), w).into_iter().collect();
        while m.len() > MOST {
            let Some(k) = m.iter().min_by_key(|(_, w)| w.since).map(|(k, _)| k.clone()) else { break };
            gone.extend(m.remove(&k));
        }
        gone
    });
    for w in gone { w.proc.close(); }
    let thread = thread.to_string();
    tokio::spawn(async move {
        crate::awake::pause(IDLE).await;
        let w = with(|m| if m.get(&thread).is_some_and(|w| w.no == no) { m.remove(&thread) } else { None });
        if let Some(w) = w { w.proc.close(); }
    });
}

/// Stops the one this thread keeps open.
pub fn let_go(thread: &str) { if let Some(w) = with(|m| m.remove(thread)) { w.proc.stop(); } }
/// Stops all that wait, e.g. because they hold files that are about to change. Replies in progress go on.
pub fn let_go_all() {
    let all: Vec<Waiting> = with(|m| m.drain().map(|(_, w)| w).collect());
    for w in all { w.proc.stop(); }
}

/// Everything Claude reads once, when it starts. If any of it changes, a new one has to be started.
pub fn signature(account: &Value, cwd: &str, args: &[String], env: &crate::proc::EnvEdits, texts: &[Option<PathBuf>], note: Option<&str>) -> String {
    let mut h = Sha256::new();
    let mut add = |b: &[u8]| { h.update((b.len() as u64).to_le_bytes()); h.update(b); };
    add(cwd.as_bytes());
    for a in args { add(a.as_bytes()); }
    for (k, v) in env { add(k.as_bytes()); add(v.as_deref().unwrap_or("\0").as_bytes()); }
    add(note.unwrap_or("").as_bytes());
    let (home, here) = (PathBuf::from(s(account, "home_dir")), Path::new(cwd));
    let device = dirs::home_dir().unwrap_or_default().join(".claude");
    let own = [home.join("settings.json"), home.join("CLAUDE.md"), home.join("plugins/installed_plugins.json"), device.join("settings.json"),
        here.join("CLAUDE.md"), here.join("CLAUDE.local.md"), here.join(".mcp.json"), here.join(".claude/settings.json"), here.join(".claude/settings.local.json")];
    for f in texts.iter().flatten().chain(&own) { add(&std::fs::read(f).unwrap_or_default()); }
    // Claude writes to this file all the time; only the connectors and the sign-in matter.
    let state: Value = std::fs::read(home.join(".claude.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
    add(state["mcpServers"].to_string().as_bytes());
    add(state["oauthAccount"]["accountUuid"].to_string().as_bytes());
    let same = |p: &str| p.replace('\\', "/").trim_end_matches('/').eq_ignore_ascii_case(cwd.replace('\\', "/").trim_end_matches('/'));
    for (_, p) in state["projects"].as_object().into_iter().flatten().filter(|(k, _)| same(k)) {
        for k in ["mcpServers", "enabledMcpjsonServers", "disabledMcpjsonServers", "disabledMcpServers"] { add(p[k].to_string().as_bytes()); }
    }
    for r in crate::db::all("SELECT path, digest FROM skill_seen ORDER BY path", &[]) { add(r.to_string().as_bytes()); }
    for r in crate::db::all("SELECT path, files FROM skill_installs ORDER BY path", &[]) { add(r.to_string().as_bytes()); }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(windows)]
fn free_mb() -> u64 {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    unsafe {
        let mut m: MEMORYSTATUSEX = std::mem::zeroed();
        m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        if GlobalMemoryStatusEx(&mut m) == 0 { 0 } else { m.ullAvailPhys / (1 << 20) }
    }
}
#[cfg(not(windows))]
fn free_mb() -> u64 { u64::MAX }

/// One message, as Claude reads them from its input. The id comes back when it starts on it.
pub fn message(id: &str, text: &str) -> String {
    format!("{}\n", serde_json::json!({ "type": "user", "uuid": id, "message": { "role": "user", "content": text } }))
}
/// Writes to the agent and gives the input back, so it can stay open. In the background: a long text only fits once it reads.
pub fn write(mut si: ChildStdin, text: String) -> JoinHandle<Option<ChildStdin>> {
    tokio::spawn(async move { (si.write_all(text.as_bytes()).await.is_ok() && si.flush().await.is_ok()).then_some(si) })
}
