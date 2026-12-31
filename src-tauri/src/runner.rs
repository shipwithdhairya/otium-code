//! Runs one turn of Claude Code or Codex headlessly for an account and normalizes the event stream.
use crate::accounts::{account_env, cli_path};
use crate::db::get_setting;
use crate::proc::{self, EnvEdits};
use crate::util::*;
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use crate::warm;

pub enum Ev {
    Session(String),
    /// From the CLI's start-up event: available slash commands and the model actually used.
    Init { commands: Vec<String>, model: Option<String> },
    Text(String),
    Thinking(String),
    ToolUse { name: String, input: Value, id: Option<String> },
    ToolResult { output: String, is_error: bool, id: Option<String> },
    Result { cost: Option<f64>, usage: Value, is_error: bool },
    Error(String),
    /// window name -> { utilization 0..1, resetsAt ms, status }
    Quota(Value),
}

#[derive(Default, Debug)]
pub struct RunResult {
    pub ok: bool,
    pub session_id: Option<String>,
    pub rate_limited: bool,
    pub reset_at: Option<i64>,
    pub error: Option<String>,
    pub final_text: Option<String>,
    pub cancelled: bool,
    /// It failed because the PC went to sleep during it: run it again.
    pub slept: bool,
}

#[derive(Default)]
pub struct Cancel { pid: Mutex<Option<u32>>, flag: AtomicBool }
impl Cancel {
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::SeqCst);
        if let Some(pid) = *self.pid.lock().unwrap() { proc::kill_tree(pid); }
    }
    /// Stops the process, without this counting as the user's Stop.
    fn kill(&self) { if let Some(pid) = *self.pid.lock().unwrap() { proc::kill_tree(pid); } }
    pub fn is_cancelled(&self) -> bool { self.flag.load(Ordering::SeqCst) }
}

/// How long an agent may stay silent after the PC woke up: normally, and while a command or tool of its own is running
/// (the longest an agent lets a command run is 10 minutes).
const QUIET: Duration = Duration::from_secs(if cfg!(test) { 6 } else { 90 });
/// How soon a Claude that was kept open must say something about a new message.
const ANSWERS: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 20 });
const QUIET_TOOL: Duration = Duration::from_secs(if cfg!(test) { 20 } else { 15 * 60 });

/// What a run is doing, for telling after a wake-up whether it is still alive.
#[derive(Default)]
struct Pulse { last: Duration, answered: Duration, tools: HashMap<String, String> }
impl Pulse {
    fn beat(&mut self, j: &Value) {
        self.last = crate::awake::clock();
        let mut open = |id: &Value, name: &Value| { if let Some(id) = id.as_str() { self.tools.insert(id.into(), name.as_str().unwrap_or("").into()); } };
        let mut done = vec![];
        for c in j["message"]["content"].as_array().into_iter().flatten() {
            if c["type"] == "tool_use" { open(&c["id"], &c["name"]); }
            if let Some(id) = c["tool_use_id"].as_str() { done.push(id.to_string()); }
        }
        let item = &j["item"];
        if j["type"] == "item.started" { open(&item["id"], if item["tool"].is_string() { &item["tool"] } else { &item["type"] }); }
        if j["type"] == "item.completed" { done.extend(item["id"].as_str().map(String::from)); }
        for id in done { self.tools.remove(&id); }
        // Only the model's own words show that its connection works.
        if j["type"] == "assistant" || (j["type"] == "item.completed" && (item["type"] == "agent_message" || item["type"] == "reasoning")) { self.answered = self.last; }
    }
    /// How long it may stay silent now (None: as long as it likes, since a push has its own limit).
    fn patience(&self) -> Option<Duration> {
        if self.tools.values().any(|n| n.ends_with("push_ticket")) { None } else if self.tools.is_empty() { Some(QUIET) } else { Some(QUIET_TOOL) }
    }
}
/// Stops a run that doesn't come back to life after the PC was asleep, so it can be started again.
async fn revive(pulse: Arc<Mutex<Pulse>>, cancel: Arc<Cancel>) {
    let mut asleep = crate::awake::asleep();
    let mut woke = None;
    loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        if crate::awake::slept(asleep) { asleep = crate::awake::asleep(); woke = Some(crate::awake::clock()); }
        let Some(w) = woke else { continue };
        let silent = {
            let p = pulse.lock().unwrap();
            if p.answered > w { woke = None; continue; }
            p.patience().is_some_and(|d| crate::awake::clock().saturating_sub(p.last.max(w)) > d)
        };
        if silent { crate::bus::log("info", "The agent didn't answer after the PC was asleep, so it is started again"); cancel.kill(); return; }
    }
}

static LIMIT_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)usage limit|rate[ _-]?limit|limit reached|hit your limit|out of (extra )?usage|quota exceeded|insufficient_quota|too many requests|\b429\b|weekly limit|5-hour limit").unwrap());

/// Best-effort guess of when a usage limit resets, from the provider's message.
pub fn parse_reset(text: &str) -> i64 {
    let t = now();
    if let Some(c) = Regex::new(r"\|(\d{10})\b").unwrap().captures(text) { return c[1].parse::<i64>().unwrap() * 1000; }
    if let Some(c) = Regex::new(r"(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}(:\d{2})?(\.\d+)?Z)").unwrap().captures(text) {
        if let Ok(d) = chrono::DateTime::parse_from_rfc3339(&c[1]) { return d.timestamp_millis(); }
    }
    if let Some(c) = Regex::new(r"(?i)(?:try again|retry|resets?) in\s+(?:(\d+)\s*h(?:ours?)?)?\s*(?:(\d+)\s*m(?:in(?:utes?)?)?)?").unwrap().captures(text) {
        let h: i64 = c.get(1).and_then(|m| m.as_str().parse().ok()).unwrap_or(0);
        let m: i64 = c.get(2).and_then(|m| m.as_str().parse().ok()).unwrap_or(0);
        if h + m > 0 { return t + (h * 60 + m) * 60_000; }
    }
    t + get_setting("default_limit_minutes", "60").parse::<i64>().unwrap_or(60) * 60_000
}

fn stringify(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().map(|x| x.as_str().map(String::from).or_else(|| x["text"].as_str().map(String::from)).unwrap_or_else(|| x.to_string())).collect::<Vec<_>>().join("\n"),
        Value::Null => String::new(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
}

#[derive(Default)]
struct St { session_id: Option<String>, final_text: Option<String>, is_error: bool, errors: Vec<String>, limit_hit: bool, limit_reset: Option<i64>,
    /// The process's cost so far, and its commands and helpers still running in the background.
    spent: f64, background: usize }

pub struct RunOpts<'a> {
    pub account: &'a Value,
    pub cwd: &'a str,
    pub prompt: String,
    pub session_id: Option<String>,
    pub permission_mode: String,
    pub extra_env: EnvEdits,
    pub mcp_config: Option<std::path::PathBuf>,
    /// Per-thread overrides (fall back to the account's model).
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Otium Code context (cloud accounts, Jira tools) given to the agent as system instructions, not as part of the user's message.
    pub system_note: Option<String>,
    /// A writable folder for the agent's scratch files (so it doesn't reach for protected places like ~/.claude).
    pub scratch: Option<std::path::PathBuf>,
    /// More folders the agent may work in besides its working directory (a ticket's folder and worktrees).
    pub extra_dirs: Vec<std::path::PathBuf>,
    pub cancel: Arc<Cancel>,
    /// The thread to keep Claude open for between messages (see `warm`).
    pub keep: Option<warm::Keep>,
}

/// Destructive commands blocked in every mode, on top of the deny / auto-mode rules in Claude's own settings.json files.
const BLOCKED: &[&str] = &["rm -rf", "rm -fr", "rm -r", "rm -R", "rm --recursive", "sudo rm", "rmdir /s", "rd /s", "del /s", "Remove-Item -Recurse",
    "Remove-Item -r", "rimraf", "git push --force", "git push -f", "git reset --hard", "git clean -f", "git clean -fd", "git clean -fdx", "mkfs", "format c:", "dd if="];

/// UTF-8, falling back to Windows-1252 for text the CLI printed in the console's code page (e.g. "5-hour limit – resets").
fn decode(b: &[u8]) -> String {
    match std::str::from_utf8(b) {
        Ok(s) => s.to_string(),
        Err(_) => b.iter().map(|&c| match c { 0x96 => '–', 0x97 => '—', 0x91 | 0x92 => '\'', 0x93 | 0x94 => '"', c if c < 0x80 => c as char, c => char::from_u32(c as u32).unwrap_or('?') }).collect(),
    }
}

/// Removes variables whose name says they hold a secret, or whose value is an address with a password in it, except the
/// ones listed in `allow`.
fn secret_vars(vars: impl Iterator<Item = (String, String)>, allow: &str) -> EnvEdits {
    static SECRET: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)(^|_)(TOKEN|SECRET|PASS|PWD|PAT|CREDENTIALS?|KEY|AUTH)(_|$)|(TOKEN|SECRET|PASSWORD|PASSWD|PASSPHRASE|APIKEY|ACCESSKEY|PRIVATEKEY)(_|\d*$)|CONNECTION_?STRING|DATABASE_URL").unwrap());
    static LOGIN: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)[a-z][a-z0-9+.-]*://[^\s/@:]*:[^\s/@]+@").unwrap());
    let keep: Vec<String> = allow.split([',', ' ', ';']).map(|x| x.trim().to_uppercase()).filter(|x| !x.is_empty()).collect();
    vars.filter(|(n, v)| (SECRET.is_match(n) || LOGIN.is_match(v)) && !["PWD", "OLDPWD", "SSH_AUTH_SOCK"].contains(&n.as_str()) && !keep.contains(&n.to_uppercase())).map(|(n, _)| (n, None)).collect()
}

fn codex_network(mode: &str, no_push: bool, setting: &str) -> bool { setting == "1" && mode == "auto" && !no_push }

/// Replaces a file in one step: another run reading it gets the old text or the new one, never a part.
pub fn write_whole(f: &Path, text: &str) -> std::io::Result<()> {
    let tmp = f.with_extension(uid("new"));
    std::fs::write(&tmp, text)?;
    // Windows refuses for a moment while someone has the file open.
    let mut r = std::fs::rename(&tmp, f);
    for _ in 0..20 { if r.is_ok() { break; } std::thread::sleep(std::time::Duration::from_millis(25)); r = std::fs::rename(&tmp, f); }
    if r.is_err() { let _ = std::fs::remove_file(&tmp); }
    r
}

/// A run that ended before the agent started: said in the conversation too, not only in the result.
fn not_started(why: String, on: &mut impl FnMut(Ev)) -> RunResult {
    on(Ev::Error(why.clone()));
    RunResult { error: Some(why), ..Default::default() }
}

pub async fn run(o: RunOpts<'_>, mut on: impl FnMut(Ev) + Send) -> RunResult {
    let claude = s(o.account, "provider") == "claude";
    // read: looks at files, changes nothing · none: only the text it is given (Claude gets no tools; Codex keeps a few of its own, none for files, commands or the web)
    let none = o.permission_mode == "none";
    let read = none || o.permission_mode == "read";
    let model = o.model.clone().filter(|m| !m.trim().is_empty()).or(os(o.account, "model"));
    let effort = crate::codex::effort_for(&s(o.account, "id"), &s(o.account, "provider"), model.as_deref(), o.effort.clone());
    // Codex doesn't say which model runs; it is the chosen one, or the default it names in its list.
    if !claude { on(Ev::Init { commands: vec![], model: model.clone().or_else(|| crate::codex::default_model(&s(o.account, "id"))) }); }
    let began = now();
    // Nothing that Skill Guard blocks may be loaded, and plugins only as the copy it scanned.
    let plugins = match crate::skills::before_run(o.account, std::iter::once(std::path::PathBuf::from(o.cwd)).chain(o.extra_dirs.iter().cloned()).collect()).await {
        Ok(p) => p,
        Err(e) => { if let Some(k) = &o.keep { drop(warm::take(k, "", None)); } return not_started(e.to_string(), &mut on) }
    };
    // An Azure secret is in the process itself (other clouds' are in files that go with the reply): it doesn't outlive the reply.
    let secret = o.extra_env.iter().any(|(k, v)| k == "AZURE_CLIENT_SECRET" && v.is_some());
    let keep = o.keep.as_ref().filter(|_| claude && !read && !secret && get_setting("keep_open", "1") == "1");
    let checked = now();
    let mut prompt = o.prompt.clone();
    let mut note_file: Option<std::path::PathBuf> = None;
    let mut args: Vec<String> = vec![];
    // Differs from message to message without making it another Claude.
    let mut once: Vec<String> = vec![];
    let mut settings_file = None;
    if claude {
        args.extend(["-p", "--output-format", "stream-json", "--verbose"].map(String::from));
        if keep.is_some() { args.extend(["--input-format", "stream-json", "--replay-user-messages"].map(String::from)); }
        // edits: change files only · auto: Claude's auto mode (runs commands, its safety checks + your settings.json rules decide) · full: no checks
        let mode = match o.permission_mode.as_str() { "full" => "bypassPermissions", "auto" => "auto", "read" | "none" => "dontAsk", _ => "acceptEdits" };
        args.extend(["--permission-mode".into(), mode.into()]);
        // Reading only: no command, edit, web or plugin tool even exists for it, and settings in the checked code
        // (which could start commands through hooks) are not loaded.
        if read { args.extend(["--tools", if none { "" } else { "Read,Grep,Glob" }, "--strict-mcp-config", "--no-session-persistence", "--setting-sources", "user"].map(String::from)); }
        // Accounts with their own config folder don't read ~/.claude/settings.json; give them the device's rules too.
        let device = dirs::home_dir().unwrap_or_default().join(".claude");
        let device_settings = device.join("settings.json");
        let theirs = if std::path::Path::new(&s(o.account, "home_dir")) == device || !device_settings.exists() { None } else {
            // Its rules can't be left out quietly: without them the agent could do what you've forbidden.
            let rules = std::fs::read(&device_settings).map_err(|e| e.to_string())
                .and_then(|b| serde_json::from_str::<Value>(String::from_utf8_lossy(&b).trim_start_matches('\u{feff}')).map_err(|e| e.to_string()));
            match rules { Ok(v) if read => Some(serde_json::json!({ "permissions": v["permissions"] })), Ok(v) => Some(v), Err(e) => return not_started(format!("Your Claude settings ({}) can't be read, so their rules can't be applied: {e}. Fix that file and try again.", device_settings.display()), &mut on) }
        };
        let f = crate::db::data_dir().join("mcp").join(if theirs.is_some() && read { "claude-read-settings.json" } else if theirs.is_some() { "claude-device-settings.json" } else { "claude-settings.json" });
        let text = crate::guard::settings(theirs).map(|v| v.to_string()).unwrap_or_default();
        let _ = std::fs::create_dir_all(f.parent().unwrap());
        // Written only when it changed: another run may be reading it.
        if std::fs::read_to_string(&f).ok().as_deref() != Some(&text) { if let Err(e) = write_whole(&f, &text) { return not_started(format!("Couldn't write the safety settings: {e}"), &mut on); } }
        args.extend(["--settings".into(), f.to_string_lossy().to_string()]);
        settings_file = Some(f);
        args.push("--disallowedTools".into());
        // Plans of its own would come up when nobody is looking.
        if keep.is_some() { args.extend(["CronCreate", "ScheduleWakeup"].map(String::from)); }
        for c in BLOCKED { args.push(format!("Bash({c}:*)")); args.push(format!("PowerShell({c}:*)")); }
        if let Some(m) = &model { args.extend(["--model".into(), m.clone()]); }
        if let Some(sid) = &o.session_id { once.extend(["--resume".into(), sid.clone()]); }
        if let Some(e) = &effort { args.extend(["--effort".into(), e.clone()]); }
        if !read { for p in &plugins { args.extend(["--plugin-dir".into(), p.to_string_lossy().to_string()]); } }
        if let Some(d) = &o.scratch { args.extend(["--add-dir".into(), d.to_string_lossy().to_string()]); }
        for d in &o.extra_dirs { args.extend(["--add-dir".into(), d.to_string_lossy().to_string()]); }
        if let Some(note) = &o.system_note {
            let f = crate::db::data_dir().join("mcp").join(format!("note-{}.txt", uid("")));
            if std::fs::create_dir_all(f.parent().unwrap()).is_ok() && std::fs::write(&f, note).is_ok() {
                once.extend(["--append-system-prompt-file".into(), f.to_string_lossy().to_string()]);
                note_file = Some(f);
            }
        }
        // Pre-approved tools: nobody is there to approve prompts in a headless run.
        let mut allowed: Vec<String> = if none { vec![] } else if read { ["Read", "Grep", "Glob"].map(String::from).to_vec() } else { vec![] };
        if let Some(cfg) = &o.mcp_config {
            args.extend(["--mcp-config".into(), cfg.to_string_lossy().to_string()]);
            allowed.push("mcp__agentdeck".into()); // Otium Code's own Jira/Confluence tools
        }
        if !allowed.is_empty() { args.push("--allowedTools".into()); args.extend(allowed); }
    } else {
        args.extend(["exec", "--json", "--skip-git-repo-check"].map(String::from));
        // Nobody is there to answer a question: the sandbox decides instead of asking (else every command is refused).
        args.extend(["-c".into(), "approval_policy='never'".into()]);
        // Windows: its sandbox must be named to be used. The one that needs no administrator, unless config.toml chooses.
        let own = std::fs::read_to_string(Path::new(&s(o.account, "home_dir")).join("config.toml")).unwrap_or_default();
        if cfg!(windows) && (read || (!own.contains("[windows]") && !own.contains("windows.sandbox"))) { args.extend(["-c".into(), "windows.sandbox='unelevated'".into()]); }
        // The ChatGPT account's own connectors (Jira, automations...) would go around the project's accounts and the audit log.
        args.extend(["--disable", "apps"].map(String::from));
        // The same command check as for Claude. Without it there is still the sandbox, except with Full Access.
        if !read {
            match crate::codex::guard(o.account).await {
                Ok(a) => args.extend(a),
                Err(e) if o.permission_mode == "full" => return not_started(format!("Codex can't run the command check ({e}), and Full Access has no sandbox. Update Codex, or choose Auto."), &mut on),
                Err(e) => crate::bus::log("warn", format!("Codex runs without the command check, in its sandbox: {e}")),
            }
        }
        // Reading only: no hooks, plugins or servers from its settings either.
        if read { args.extend(["--ignore-user-config", "--ephemeral", "--disable", "plugins", "--disable", "hooks"].map(String::from)); }
        if none { for f in ["shell_tool", "unified_exec", "view_image", "browser_use", "browser_use_external", "in_app_browser", "image_generation", "multi_agent", "tool_suggest"] { args.extend(["--disable".into(), f.into()]); } args.extend(["-c".into(), "web_search='disabled'".into()]); }
        // Repositories describe themselves in CLAUDE.md more often than in AGENTS.md.
        args.extend(["-c".into(), "project_doc_fallback_filenames=['CLAUDE.md']".into()]);
        // Its sandbox has no network, so it can't push work that waits for a review.
        let no_push = o.extra_env.iter().any(|(k, _)| k == "AGENTDECK_NO_PUSH");
        if o.permission_mode == "full" && !no_push { args.push("--dangerously-bypass-approvals-and-sandbox".into()); } else { args.extend(["--sandbox".into(), if read { "read-only" } else { "workspace-write" }.into()]); }
        // Said outright, so a config.toml can't decide it. Off unless Settings allows it: the sandbox can read the whole disk and
        // the command check only knows some commands, so a network would let a hostile ticket send private files out.
        args.extend(["-c".into(), format!("sandbox_workspace_write.network_access={}", codex_network(&o.permission_mode, no_push, &get_setting("codex_network", "0")))]);
        if !read { for d in o.scratch.iter().chain(&o.extra_dirs) { args.extend(["--add-dir".into(), d.to_string_lossy().to_string()]); } }
        if let Some(m) = &model { args.extend(["--model".into(), m.clone()]); }
        if let Some(e) = &effort { args.extend(["-c".into(), format!("model_reasoning_effort='{e}'")]); }
        if let Some(note) = &o.system_note { if !prompt.trim_start().starts_with('/') { prompt = format!("{note}\n\n{prompt}"); } }
        if let Some(cfg) = &o.mcp_config {
            if let Some(srv) = std::fs::read_to_string(cfg).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).map(|v| v["mcpServers"]["agentdeck"].clone()) {
                let lit = |x: &str| format!("'{}'", x.replace('\'', ""));
                args.extend(["-c".into(), format!("mcp_servers.agentdeck.command={}", lit(&s(&srv, "command")))]);
                let env: Vec<String> = srv["env"].as_object().map(|o| o.iter().map(|(k, v)| format!("{k}={}", lit(v.as_str().unwrap_or("")))).collect()).unwrap_or_default();
                args.extend(["-c".into(), format!("mcp_servers.agentdeck.env={{{}}}", env.join(","))]);
                // Otium Code checks these calls itself, and nobody is there to approve them.
                args.extend(["-c".into(), "mcp_servers.agentdeck.default_tools_approval_mode='approve'".into()]);
                args.extend(["-c".into(), format!("mcp_servers.agentdeck.tool_timeout_sec={}", crate::mcp::TOOL_LIMIT_MS / 1000)]);
            }
        }
        if let Some(sid) = &o.session_id { args.extend(["resume".into(), sid.clone()]); }
        args.push("-".into());
    }
    let exe = cli_path(if claude { "claude" } else { "codex" });
    let mut env = if get_setting("clean_env", "0") == "1" { secret_vars(std::env::vars_os().map(|(k, v)| (k.to_string_lossy().into_owned(), v.to_string_lossy().into_owned())), &get_setting("env_allow", "")) } else { vec![] };
    env.extend(account_env(o.account));
    env.extend(o.extra_env.clone());

    let sig = keep.map(|_| warm::signature(o.account, o.cwd, &args, &env, &[settings_file, o.mcp_config.clone()], o.system_note.as_deref())).unwrap_or_default();
    let mut open = keep.and_then(|t| warm::take(t, &sig, o.session_id.as_deref()));
    args.splice(0..0, once);
    let _busy = crate::awake::Busy::new();
    let asleep = crate::awake::asleep();
    let mut st;
    let (status, stderr_text) = loop {
        let again = open.is_some();
        let mut p = match open.take() {
            Some(p) => p,
            None => {
                let mut cmd = proc::command(&exe, &args, &env, Some(Path::new(o.cwd)));
                cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
                match cmd.spawn() {
                    Ok(c) => warm::Proc::of(c),
                    Err(e) => return not_started(format!("Failed to start {exe}: {e}"), &mut on),
                }
            }
        };
        p.err.lock().unwrap().clear();
        // Said in the log, so that a slow start can be explained.
        if now() - began > 3000 { crate::bus::log("info", format!("Getting the agent ready took {:.1} s, {:.1} s of it for Skill Guard", (now() - began) as f64 / 1e3, (checked - began) as f64 / 1e3)); }
        *o.cancel.pid.lock().unwrap() = p.child.id();
        if o.cancel.is_cancelled() { o.cancel.kill(); } // Stop was pressed while it was starting
        let pulse = Arc::new(Mutex::new(Pulse::default()));
        let reviver = tokio::spawn(revive(pulse.clone(), o.cancel.clone()));
        let _reviver = Aborts(reviver.abort_handle());
        st = St { session_id: o.session_id.clone(), spent: p.spent, ..Default::default() };
        let id = uuid::Uuid::new_v4().to_string();
        let mut input = p.stdin.take().map(|si| warm::write(si, if keep.is_some() { warm::message(&id, &prompt) } else { prompt.clone() }));
        // Without `keep`, the end of its input is what tells the agent to begin.
        if keep.is_none() { if let Some(t) = input.take() { tokio::spawn(async move { drop(t.await); }); } }
        let (mut begun, mut stays, mut heard) = (false, false, false);
        loop {
            // One that was open answers at once that it has the message. If not, it hangs.
            let raw = if again && !heard {
                match tokio::time::timeout(ANSWERS, p.lines.recv()).await { Ok(x) => x, Err(_) => { o.cancel.kill(); None } }
            } else { p.lines.recv().await };
            let Some(raw) = raw else { break };
            heard = true;
            let line = decode(&raw);
            let l = line.trim();
            if l.is_empty() { continue; }
            if !l.starts_with('{') { if LIMIT_RE.is_match(l) { st.errors.push(l.to_string()); } continue; }
            let Ok(j) = serde_json::from_str::<Value>(l) else { continue };
            pulse.lock().unwrap().beat(&j);
            if claude { on_claude(&j, &mut st, &mut on) } else { on_codex(&j, &mut st, &mut on) }
            if keep.is_none() { continue; }
            begun |= j["uuid"] == id.as_str() || (j["command_uuid"] == id.as_str() && j["state"] == "started");
            // The reply to this message, not one Claude gave by itself because something in the background had ended.
            if !begun || j["type"] != "result" || j["origin"]["kind"] == "task-notification" { continue; }
            let si = match input.take() { Some(t) => t.await.ok().flatten(), None => None };
            // Something in the background ends with the reply, as it always did; so does a Claude that had an error.
            stays = si.is_some() && !st.is_error && !st.limit_hit && st.background == 0 && !o.cancel.is_cancelled();
            if stays { p.stdin = si; break; }
        }
        reviver.abort();
        // From here on, Stop has nothing left to stop.
        *o.cancel.pid.lock().unwrap() = None;
        if stays && o.cancel.is_cancelled() {
            stays = false;
            p.stdin = None;
            if let Some(pid) = p.child.id() { proc::kill_tree(pid); }
        }
        if stays {
            p.spent = st.spent;
            let text = tail(&decode(&p.err.lock().unwrap()), 50_000);
            match (keep, st.session_id.clone()) { (Some(t), Some(sid)) => warm::keep(t, sig, sid, p), _ => p.stop() }
            break (Some(0), text);
        }
        drop(input);
        let status = p.child.wait().await.ok().and_then(|s| s.code());
        // It had ended or hung while it waited, and never saw the message: a new one gets it.
        if again && !begun && !o.cancel.is_cancelled() { continue; }
        let _ = p.err_task.await;
        let text = tail(&decode(&p.err.lock().unwrap()), 50_000);
        break (status, text);
    };
    if let Some(f) = note_file { let _ = std::fs::remove_file(f); }
    // Codex names a refused command only here.
    if !claude { for l in stderr_text.lines() { if let Some((_, why)) = l.split_once("Command blocked by PreToolUse hook: ") { on(Ev::ToolResult { output: why.trim().into(), is_error: true, id: None }); } } }
    let cancelled = o.cancel.is_cancelled();
    let code = status.unwrap_or(-1);
    let mut all_err = st.errors.clone();
    if !stderr_text.trim().is_empty() { all_err.push(stderr_text.trim().to_string()); }
    let err_text = all_err.join("\n");
    let failed = cancelled || code != 0 || st.is_error;
    let rate_limited = !cancelled && (st.limit_hit || (failed && LIMIT_RE.is_match(&err_text)));
    let slept = failed && !cancelled && !rate_limited && crate::awake::cut_short(asleep);
    if failed && !cancelled && !slept && !err_text.is_empty() { on(Ev::Error(truncate(&err_text, 4000))); }
    RunResult {
        ok: !failed,
        session_id: st.session_id,
        rate_limited,
        reset_at: if rate_limited { Some(st.limit_reset.unwrap_or_else(|| parse_reset(&err_text))) } else { None },
        error: if failed { Some(if cancelled { "Cancelled".into() } else if err_text.is_empty() { format!("exit code {code}") } else { truncate(&err_text, 4000) }) } else { None },
        final_text: st.final_text,
        cancelled,
        slept,
    }
}

/// Ends a background task when dropped.
struct Aborts(tokio::task::AbortHandle);
impl Drop for Aborts { fn drop(&mut self) { self.0.abort(); } }

fn on_claude(j: &Value, st: &mut St, on: &mut impl FnMut(Ev)) {
    match j["type"].as_str().unwrap_or("") {
        "system" => {
            if j["subtype"] == "init" {
                if let Some(sid) = j["session_id"].as_str() { st.session_id = Some(sid.into()); on(Ev::Session(sid.into())); }
                let commands = j["slash_commands"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
                on(Ev::Init { commands, model: os(j, "model") });
            }
            if j["subtype"] == "background_tasks_changed" { st.background = j["tasks"].as_array().map_or(0, |a| a.len()); }
            if j["subtype"] == "api_error" { st.errors.push(stringify(&j["error"])); }
        }
        "assistant" => {
            for c in j["message"]["content"].as_array().cloned().unwrap_or_default() {
                match c["type"].as_str().unwrap_or("") {
                    "text" => if let Some(t) = c["text"].as_str() { if !t.is_empty() { on(Ev::Text(t.into())) } },
                    "thinking" => if let Some(t) = c["thinking"].as_str() { if !t.is_empty() { on(Ev::Thinking(t.into())) } },
                    "tool_use" => on(Ev::ToolUse { name: s(&c, "name"), input: c["input"].clone(), id: os(&c, "id") }),
                    _ => {}
                }
            }
        }
        "user" => {
            for c in j["message"]["content"].as_array().cloned().unwrap_or_default() {
                if c["type"] == "tool_result" {
                    on(Ev::ToolResult { output: truncate(&stringify(&c["content"]), 20_000), is_error: b(&c, "is_error"), id: os(&c, "tool_use_id") });
                }
            }
        }
        "result" => {
            if let Some(sid) = j["session_id"].as_str() { st.session_id = Some(sid.into()); }
            st.final_text = j["result"].as_str().map(String::from);
            st.is_error = b(j, "is_error") || j["subtype"].as_str().map(|x| x != "success").unwrap_or(false);
            if st.is_error { st.errors.push(stringify(if j["result"].is_null() { &j["subtype"] } else { &j["result"] })); }
            // The sum since the process started; a message costs what was added.
            let cost = j["total_cost_usd"].as_f64().map(|t| { let c = if t >= st.spent { t - st.spent } else { t }; st.spent = t; c });
            on(Ev::Result { cost, usage: j["usage"].clone(), is_error: st.is_error });
        }
        "rate_limit_event" => {
            let info = &j["rate_limit_info"];
            let mut windows = serde_json::Map::new();
            if let Some(w) = info["unifiedWindows"].as_object() {
                for (name, x) in w {
                    windows.insert(name.clone(), json!({ "utilization": x["utilization"].as_f64().unwrap_or(0.0),
                        "resetsAt": x["resetsAt"].as_i64().map(|r| r * 1000), "status": x["status"] }));
                }
            }
            if !windows.is_empty() { on(Ev::Quota(Value::Object(windows))); }
            if let Some(status) = info["status"].as_str() {
                if status != "allowed" && status != "allowed_warning" {
                    st.limit_hit = true;
                    st.limit_reset = info["resetsAt"].as_i64().map(|r| r * 1000);
                    st.errors.push(format!("Usage limit reached ({})", info["rateLimitType"].as_str().unwrap_or("limit")));
                }
            }
        }
        _ => {}
    }
}

fn on_codex(j: &Value, st: &mut St, on: &mut impl FnMut(Ev)) {
    let t = j["type"].as_str().or(j["msg"]["type"].as_str()).unwrap_or("");
    // Rate-limit snapshots (token_count events carry rate_limits.{primary,secondary}.used_percent).
    for rl in [&j["rate_limits"], &j["msg"]["rate_limits"], &j["info"]["rate_limits"], &j["msg"]["info"]["rate_limits"]] {
        if let Some(obj) = rl.as_object() {
            let mut windows = serde_json::Map::new();
            for (name, w) in obj {
                let Some(pct) = w["used_percent"].as_f64() else { continue };
                let reset = w["resets_in_seconds"].as_f64().map(|s| now() + (s * 1000.0) as i64)
                    .or_else(|| w["resets_at"].as_f64().map(|s| (s * 1000.0) as i64));
                windows.insert(name.clone(), json!({ "utilization": pct / 100.0, "resetsAt": reset }));
            }
            if !windows.is_empty() { on(Ev::Quota(Value::Object(windows))); }
        }
    }
    if t == "thread.started" { if let Some(id) = j["thread_id"].as_str() { st.session_id = Some(id.into()); on(Ev::Session(id.into())); } return; }
    if t == "item.started" || t == "item.completed" {
        let it = &j["item"];
        let ty = it["type"].as_str().unwrap_or("");
        if t == "item.started" && ty != "command_execution" { return; }
        match ty {
            "agent_message" => { let x = s(it, "text"); st.final_text = Some(x.clone()); on(Ev::Text(x)); }
            "reasoning" => on(Ev::Thinking(s(it, "text"))),
            "mcp_tool_call" if t == "item.completed" => {
                let err = s(it, "status") == "failed" || !it["error"].is_null();
                let out = os(&it["error"], "message").unwrap_or_else(|| it["result"]["content"].as_array().map(|a| a.iter().filter_map(|x| x["text"].as_str()).collect::<Vec<_>>().join("\n")).unwrap_or_default());
                on(Ev::ToolUse { name: format!("{}.{}", s(it, "server"), s(it, "tool")), input: it["arguments"].clone(), id: os(it, "id") });
                on(Ev::ToolResult { output: truncate(&out, 20_000), is_error: err, id: os(it, "id") });
            }
            "command_execution" => {
                if t == "item.started" { on(Ev::ToolUse { name: "shell".into(), input: json!({ "command": it["command"] }), id: os(it, "id") }); }
                else { on(Ev::ToolResult { output: truncate(&s(it, "aggregated_output"), 20_000), is_error: it["exit_code"].as_i64().map(|c| c != 0).unwrap_or(s(it, "status") == "failed"), id: os(it, "id") }); }
            }
            "file_change" => on(Ev::ToolUse { name: "edit".into(), input: it["changes"].clone(), id: os(it, "id") }),
            "web_search" => on(Ev::ToolUse { name: "web_search".into(), input: json!({ "query": it["query"] }), id: os(it, "id") }),
            "error" if s(it, "severity") == "warning" => {}
            "error" => st.errors.push(s(it, "message")),
            _ => {}
        }
        return;
    }
    if t == "turn.completed" { on(Ev::Result { cost: None, usage: j["usage"].clone(), is_error: false }); return; }
    if t == "turn.failed" || t == "error" {
        st.is_error = true;
        st.errors.push(os(&j["error"], "message").or(os(j, "message")).unwrap_or_else(|| j.to_string()));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn settings_are_never_read_half_written() {
        let d = std::env::temp_dir().join(crate::util::uid("whole"));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("s.json");
        let texts = ["a".repeat(300_000), "b".repeat(200_000)];
        super::write_whole(&f, &texts[0]).unwrap();
        std::thread::scope(|s| {
            for n in 0..2 { let (f, texts) = (&f, &texts); s.spawn(move || for i in 0..40 { super::write_whole(f, &texts[(i + n) % 2]).unwrap(); }); }
            for _ in 0..200 { if let Ok(t) = std::fs::read_to_string(&f) { assert!(texts.contains(&t), "{} bytes", t.len()); } }
        });
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
        std::fs::remove_dir_all(&d).unwrap();
    }
    #[test]
    fn a_running_command_may_stay_silent_longer() {
        use super::*;
        let mut p = Pulse::default();
        let mut beat = |j: Value| { p.beat(&j); (p.patience(), p.answered == p.last) };
        assert_eq!(beat(json!({ "type": "assistant", "message": { "content": [{ "type": "tool_use", "id": "t1", "name": "Bash" }] } })), (Some(QUIET_TOOL), true));
        std::thread::sleep(Duration::from_millis(40));
        assert_eq!(beat(json!({ "type": "user", "message": { "content": [{ "type": "tool_result", "tool_use_id": "t1" }] } })), (Some(QUIET), false));
        assert_eq!(beat(json!({ "type": "item.started", "item": { "id": "i1", "type": "mcp_tool_call", "tool": "push_ticket" } })).0, None);
        assert_eq!(beat(json!({ "type": "item.completed", "item": { "id": "i1", "type": "mcp_tool_call" } })).0, Some(QUIET));
    }
    #[test]
    fn codex_has_no_network_unless_allowed() {
        let n = super::codex_network;
        assert_eq!([n("auto", false, "0"), n("auto", false, "1"), n("auto", true, "1"), n("edits", false, "1"), n("read", false, "1")], [false, true, false, false, false]);
    }
    #[test]
    fn secrets_in_the_environment_are_left_out() {
        let names = ["GITHUB_TOKEN", "NPM_TOKEN", "DB_PASSWORD", "STRIPE_API_KEY", "PATH", "PWD", "TOKENIZERS_PARALLELISM", "AUTHOR", "KEYBOARD", "PGPASSWORD", "ENCRYPTION_KEY", "MYAPPSECRET"].map(|n| (n.to_string(), "x".to_string())).into_iter()
            .chain([("REDIS_URL".to_string(), "redis://u:pw@h/0".to_string()), ("HOME_URL".into(), "https://example.com:80/a@b".into())]);
        let gone: Vec<String> = super::secret_vars(names, "npm_token, X").into_iter().map(|x| x.0).collect();
        assert_eq!(gone, ["GITHUB_TOKEN", "DB_PASSWORD", "STRIPE_API_KEY", "PGPASSWORD", "ENCRYPTION_KEY", "MYAPPSECRET", "REDIS_URL"]);
    }
}
