//! AI accounts: each Claude / Codex account has its own config home so several logins coexist.
use crate::db::{self, data_dir, get_setting};
use crate::proc::{self, EnvEdits};
use crate::secrets::{dec, encrypt};
use crate::util::*;
use crate::bus;
use serde_json::{json, Value};

pub fn cli_path(provider: &str) -> String {
    get_setting(if provider == "claude" { "claude_path" } else { "codex_path" }, provider)
}

// Inherited auth variables must never leak into a child, or every account would act as the parent's login.
const STRIP_ENV: &[&str] = &[
    "ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "CLAUDE_CODE_OAUTH_TOKEN", "CLAUDE_CONFIG_DIR", "CLAUDECODE",
    "CLAUDE_CODE_ENTRYPOINT", "CLAUDE_CODE_SSE_PORT", "OPENAI_API_KEY", "CODEX_API_KEY", "CODEX_HOME",
];

pub fn account_env(a: &Value) -> EnvEdits {
    let mut env: EnvEdits = STRIP_ENV.iter().map(|k| (k.to_string(), None)).collect();
    let secret = dec(a, "secret");
    let mode = s(a, "auth_mode");
    if s(a, "provider") == "claude" {
        env.push(("CLAUDE_CONFIG_DIR".into(), Some(s(a, "home_dir"))));
        if mode == "token" && !secret.is_empty() { env.push(("CLAUDE_CODE_OAUTH_TOKEN".into(), Some(secret))); }
        else if mode == "apikey" && !secret.is_empty() { env.push(("ANTHROPIC_API_KEY".into(), Some(secret))); }
    } else {
        env.push(("CODEX_HOME".into(), Some(s(a, "home_dir"))));
        if mode == "apikey" && !secret.is_empty() {
            env.push(("OPENAI_API_KEY".into(), Some(secret.clone())));
            env.push(("CODEX_API_KEY".into(), Some(secret)));
        }
    }
    env
}

pub fn list() -> Vec<Value> {
    db::all("SELECT * FROM ai_accounts ORDER BY created_at", &[])
}
pub fn get(id: &str) -> Option<Value> {
    db::get("SELECT * FROM ai_accounts WHERE id = ?1", &[&id])
}

pub fn quota_of(a: &Value) -> Value {
    a["quota_json"].as_str().and_then(|t| serde_json::from_str(t).ok()).unwrap_or(json!({}))
}

/// Why an account can't take work right now, or None if it can.
pub fn unavailable_reason(a: &Value) -> Option<String> {
    let t = now();
    if let Some(until) = oi(a, "limited_until") {
        if until > t {
            let when = chrono::DateTime::from_timestamp_millis(until).map(|d| d.with_timezone(&chrono::Local).format("%d %b %H:%M").to_string()).unwrap_or_default();
            return Some(format!("limited until {when}"));
        }
    }
    let threshold = get_setting("usage_threshold", "95").parse::<f64>().unwrap_or(95.0) / 100.0;
    if let Value::Object(w) = quota_of(a) {
        for (name, win) in w {
            if let Some(r) = win["resetsAt"].as_i64() { if r <= t { continue; } }
            let u = win["utilization"].as_f64().unwrap_or(0.0);
            if u >= threshold {
                let label = match name.as_str() { "five_hour" => "5-hour".to_string(), "seven_day" => "weekly".to_string(), n => n.replace('_', "-") };
                let resets = win["resetsAt"].as_i64().and_then(chrono::DateTime::from_timestamp_millis)
                    .map(|d| format!(", resets {}", d.with_timezone(&chrono::Local).format("%a %d %b %H:%M"))).unwrap_or_default();
                return Some(format!("{label} usage at {}%{resets}", (u * 100.0).round()));
            }
        }
    }
    None
}
pub fn is_available(a: &Value) -> bool { unavailable_reason(a).is_none() }

pub fn public(a: &Value) -> Value {
    let mut v = a.clone();
    let reason = unavailable_reason(a);
    let o = v.as_object_mut().unwrap();
    o.insert("has_secret".into(), json!(a["secret"].is_string()));
    // A window whose reset time has passed is back to 0%, whatever the last reading said.
    let mut q = quota_of(a);
    if let Some(w) = q.as_object_mut() {
        for win in w.values_mut() {
            if win["resetsAt"].as_i64().map(|r| r <= now()).unwrap_or(false) { win["utilization"] = json!(0.0); win["reset"] = json!(true); }
        }
    }
    o.insert("quota".into(), q);
    o.insert("limited".into(), json!(reason.is_some()));
    o.insert("limited_reason".into(), json!(reason));
    o.remove("secret");
    o.remove("quota_json");
    v
}

/// Accounts sign in with a subscription in the provider's own program, or use an API key (what both providers recommend for
/// automation). Claude sign-in tokens may only be kept by Claude Code itself.
fn check_mode(provider: &str, mode: &str) -> R<()> {
    if mode == "login" || mode == "apikey" || mode == "token" && provider == "claude" && cfg!(feature = "personal") { return Ok(()); }
    anyhow::bail!("Sign in with your subscription, in {}'s own sign-in, or use an API key", if provider == "claude" { "Claude Code" } else { "Codex" })
}
fn changed() { bus::invalidate("accounts"); bus::invalidate("graph"); }

pub fn create(i: &Value) -> R<Value> {
    let id = uid("ai_");
    let provider = if s(i, "provider") == "codex" { "codex" } else { "claude" };
    let mut home = s(i, "home_dir").trim().to_string();
    if home.is_empty() && b(i, "use_default_home") {
        home = dirs::home_dir().unwrap_or_default().join(if provider == "claude" { ".claude" } else { ".codex" }).to_string_lossy().to_string();
    }
    if home.is_empty() { home = data_dir().join("accounts").join(&id).to_string_lossy().to_string(); }
    std::fs::create_dir_all(&home)?;
    let secret = os(i, "secret").map(|x| encrypt(&x));
    let mode = os(i, "auth_mode").unwrap_or("login".into());
    check_mode(provider, &mode)?;
    db::run("INSERT INTO ai_accounts(id, provider, label, home_dir, auth_mode, secret, model, created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
        &[&id, &provider, &s(i, "label"), &home, &mode, &secret, &os(i, "model"), &now()]);
    changed();
    Ok(public(&get(&id).unwrap()))
}

pub fn update(id: &str, p: &Value) -> R<()> {
    let a = get(id).ok_or_else(|| anyhow::anyhow!("Account not found"))?;
    let label = os(p, "label").unwrap_or(s(&a, "label"));
    let mode = os(p, "auth_mode").unwrap_or(s(&a, "auth_mode"));
    if mode != s(&a, "auth_mode") { check_mode(&s(&a, "provider"), &mode)?; }
    let model = if has(p, "model") { os(p, "model") } else { os(&a, "model") };
    let secret = os(p, "secret").map(|x| encrypt(&x)).or(os(&a, "secret"));
    db::run("UPDATE ai_accounts SET label=?1, auth_mode=?2, model=?3, secret=?4 WHERE id=?5", &[&label, &mode, &model, &secret, &id]);
    crate::warm::let_go_all(); // none may go on with the old sign-in
    changed();
    Ok(())
}

pub fn delete(id: &str) {
    crate::warm::let_go_all();
    db::run("DELETE FROM skill_installs WHERE account_id = ?1", &[&id]);
    db::run("DELETE FROM ai_accounts WHERE id = ?1", &[&id]);
    for p in db::all("SELECT id, ai_chain FROM pipelines", &[]) {
        let chain: Vec<String> = ids(&s(&p, "ai_chain")).into_iter().filter(|x| x != id).collect();
        db::run("UPDATE pipelines SET ai_chain = ?1 WHERE id = ?2", &[&serde_json::to_string(&chain).unwrap(), &s(&p, "id")]);
    }
    changed();
}

pub fn set_limited(id: &str, until: Option<i64>) {
    match until {
        None => db::run("UPDATE ai_accounts SET limited_until = NULL, quota_json = NULL WHERE id = ?1", &[&id]),
        Some(u) => db::run("UPDATE ai_accounts SET limited_until = ?1 WHERE id = ?2", &[&u, &id]),
    };
    changed();
}

pub fn set_quota(id: &str, windows: &Value) {
    db::run("UPDATE ai_accounts SET quota_json = ?1, quota_at = ?2 WHERE id = ?3", &[&windows.to_string(), &now(), &id]);
    changed();
}

/// Ask the CLI who is logged in for this account's config home.
pub async fn status(id: &str) -> R<Value> {
    let a = get(id).ok_or_else(|| anyhow::anyhow!("Account not found"))?;
    let env = account_env(&a);
    let token_auth = s(&a, "auth_mode") != "login" && a["secret"].is_string();
    if s(&a, "provider") == "claude" {
        let r = proc::capture(&cli_path("claude"), &["auth".into(), "status".into(), "--json".into()], &env, None, None, 30).await;
        return Ok(match serde_json::from_str::<Value>(&r.out) {
            Ok(j) => {
                let detail = if let Some(e) = os(&j, "email") {
                    let mut d = e;
                    if let Some(o) = os(&j, "orgName") { d += &format!(" · {o}"); }
                    if let Some(t) = os(&j, "subscriptionType") { d += &format!(" · {t}"); }
                    d
                } else if token_auth { format!("{} configured", s(&a, "auth_mode")) } else { s(&j, "authMethod") };
                json!({ "loggedIn": b(&j, "loggedIn") || token_auth, "detail": detail })
            }
            Err(_) => json!({ "loggedIn": false, "detail": truncate(if r.err.is_empty() { "claude CLI not found" } else { &r.err }, 300) }),
        });
    }
    let r = proc::capture(&cli_path("codex"), &["login".into(), "status".into()], &env, None, None, 30).await;
    let text = format!("{}{}", r.out, r.err).trim().to_string();
    let logged = r.code == 0 && !text.to_lowercase().contains("not logged in");
    Ok(json!({ "loggedIn": logged || (s(&a, "auth_mode") == "apikey" && a["secret"].is_string()),
               "detail": if text.is_empty() && r.code == -1 { "codex CLI not found".to_string() } else { truncate(&text, 300) } }))
}

/// Open a real terminal window where the user completes the provider's interactive login for this account.
pub fn launch_login(id: &str) -> R<Value> {
    let a = get(id).ok_or_else(|| anyhow::anyhow!("Account not found"))?;
    let exe = proc::resolve(&cli_path(&s(&a, "provider")));
    let args: Vec<&str> = if s(&a, "provider") == "claude" { vec!["auth", "login"] } else { vec!["login"] };
    let mut c = std::process::Command::new(&exe);
    c.args(&args);
    for (k, v) in account_env(&a) {
        match v { Some(v) => { c.env(k, v); } None => { c.env_remove(k); } }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0000_0010); // CREATE_NEW_CONSOLE: a visible terminal for the interactive login
    }
    #[cfg(not(windows))]
    {
        anyhow::bail!("Run this in a terminal: {}={:?} {:?} {}", if s(&a, "provider") == "claude" { "CLAUDE_CONFIG_DIR" } else { "CODEX_HOME" }, s(&a, "home_dir"), exe, args.join(" "));
    }
    #[allow(unreachable_code)]
    {
        c.spawn().map_err(|e| anyhow::anyhow!("Could not start {}: {e}", exe.display()))?;
        bus::log("info", format!("Opened login terminal for {}", s(&a, "label")));
        Ok(json!({ "ok": true }))
    }
}
