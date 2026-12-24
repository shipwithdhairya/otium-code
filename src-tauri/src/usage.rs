//! Live usage for Claude accounts. Every few minutes, asks Claude for the account's 5-hour and weekly usage the same
//! way Claude Code's /usage screen does, signed in as that account (its own `.credentials.json`). This sees usage from
//! every Claude Code session, not only Otium Code's runs. The endpoint is not a documented API: if it fails, the
//! numbers from the last Otium Code run stay, and they still drop to 0% once their reset time passes.
use crate::{accounts, bus, db};
use crate::util::*;
use serde_json::{json, Map, Value};
use std::time::Duration;

const URL: &str = "https://api.anthropic.com/api/oauth/usage";

/// The account's sign-in token, if it signs in with a Claude subscription and the token hasn't expired.
/// Otium Code never refreshes the token itself; Claude Code does that the next time it runs.
fn token(a: &Value) -> Option<String> {
    // Anthropic doesn't allow a product to handle Claude sign-in tokens, so only a personal build (`--features personal`)
    // does this. Otherwise usage comes from Claude Code itself, with every run.
    if !cfg!(feature = "personal") { return None; }
    if s(a, "provider") != "claude" || s(a, "auth_mode") == "apikey" { return None; }
    let path = std::path::Path::new(&s(a, "home_dir")).join(".credentials.json");
    let creds: Value = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    let o = &creds["claudeAiOauth"];
    if o["expiresAt"].as_i64().map(|e| e <= now() + 30_000).unwrap_or(false) { return None; }
    o["accessToken"].as_str().map(String::from)
}

/// Turns the reply into Otium Code's form: window name → { utilization 0..1, resetsAt ms }. Windows with no number are skipped.
fn windows(r: &Value) -> Map<String, Value> {
    let mut out = Map::new();
    for (name, w) in r.as_object().cloned().unwrap_or_default() {
        let Some(pct) = w["utilization"].as_f64() else { continue };
        let reset = w["resets_at"].as_str().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).map(|d| d.timestamp_millis());
        out.insert(name, json!({ "utilization": pct / 100.0, "resetsAt": reset, "live": true }));
    }
    out
}

/// Refreshes one account. Ok(false) when it can't be checked live (API key, Codex, signed out, expired token).
pub async fn refresh_one(a: &Value) -> R<bool> {
    if s(a, "provider") == "codex" { return crate::codex::refresh_usage(a).await; }
    let Some(tok) = token(a) else { return Ok(false) };
    let res = reqwest::Client::new().get(URL).bearer_auth(tok)
        .header("anthropic-beta", "oauth-2025-04-20").header("User-Agent", "Otium Code")
        .timeout(Duration::from_secs(20)).send().await?;
    let status = res.status();
    if !status.is_success() { anyhow::bail!("Usage check returned {status}"); }
    let w = windows(&res.json::<Value>().await?);
    if w.is_empty() { anyhow::bail!("Usage check returned no usage windows"); }
    let id = s(a, "id");
    // Live numbers are the truth: if every window is under 100%, an old "limited until" mark no longer applies.
    if w.values().all(|x| x["utilization"].as_f64().unwrap_or(0.0) < 1.0) {
        db::run("UPDATE ai_accounts SET limited_until = NULL WHERE id = ?1 AND limited_until IS NOT NULL", &[&id]);
    }
    accounts::set_quota(&id, &Value::Object(w));
    Ok(true)
}

static FAILING: once_cell::sync::Lazy<std::sync::Mutex<std::collections::HashSet<String>>> = once_cell::sync::Lazy::new(Default::default);

pub async fn refresh_all() { refresh(true).await }
async fn refresh(codex: bool) {
    for a in accounts::list().into_iter().filter(|a| codex || s(a, "provider") != "codex") {
        let id = s(&a, "id");
        match refresh_one(&a).await {
            // Log a failure once, not every 3 minutes.
            Err(e) => { if FAILING.lock().unwrap().insert(id) { bus::log("warn", format!("Couldn't check live usage for \"{}\": {e}", s(&a, "label"))); } }
            Ok(_) => { FAILING.lock().unwrap().remove(&id); }
        }
    }
}

/// Checks every Claude account at start-up and then every 3 minutes, and Codex every 15 (that starts a process).
pub async fn worker() {
    for n in 0u32.. {
        refresh(n % 5 == 0).await;
        tokio::time::sleep(Duration::from_secs(180)).await;
    }
}
