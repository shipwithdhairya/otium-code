//! What Codex itself says about an account: the models it may use, its usage, and its skills. Asked over Codex's own local
//! interface (`codex app-server`), so nothing here reads or sends a sign-in token.
use crate::{accounts, proc};
use crate::util::*;
use once_cell::sync::Lazy;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// Runs the questions in one short-lived Codex process; one that fails answers null.
async fn ask(acc: &Value, questions: &[(&str, Value)]) -> R<Vec<Value>> { ask_with(acc, &[], questions).await }
async fn ask_with(acc: &Value, more: &[String], questions: &[(&str, Value)]) -> R<Vec<Value>> {
    let mut c = proc::command(&accounts::cli_path("codex"), &[&["app-server".to_string()], more].concat(), &accounts::account_env(acc), Some(crate::db::data_dir()));
    c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
    let mut child = c.spawn().map_err(|e| anyhow::anyhow!("Codex couldn't be started: {e}"))?;
    let pid = child.id();
    let (mut si, so) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
    let talk = async {
        let mut lines = BufReader::new(so).lines();
        let mut out = vec![];
        let hello = ("initialize", json!({ "clientInfo": { "name": "agentdeck", "version": env!("CARGO_PKG_VERSION") } }));
        for (id, (method, params)) in std::iter::once(&hello).chain(questions).enumerate() {
            si.write_all(format!("{}\n", json!({ "id": id, "method": method, "params": params })).as_bytes()).await?;
            let r = loop {
                let Some(l) = lines.next_line().await? else { anyhow::bail!("Codex ended early") };
                if let Ok(v) = serde_json::from_str::<Value>(&l) { if v["id"] == json!(id) && v.get("method").is_none() { break v; } }
            };
            if id == 0 { si.write_all(b"{\"method\":\"initialized\"}\n").await?; } else { out.push(r["result"].clone()); }
        }
        Ok(out)
    };
    let r = tokio::time::timeout(Duration::from_secs(40), talk).await.map_err(|_| anyhow::anyhow!("Codex didn't answer in time")).and_then(|x| x);
    if let Some(p) = pid { proc::kill_tree(p); }
    let _ = child.wait().await;
    r
}

/// The arguments that make Codex run the command check (guard.rs) before each command and patch of one run. Codex only runs
/// hooks whose exact definition is trusted; this trusts the check and nothing else, for this run only. Codex itself says
/// what the definition's fingerprint is, and is then asked whether it will really run it.
pub async fn guard(acc: &Value) -> R<Vec<String>> {
    static KNOWN: Lazy<Mutex<Option<(String, String)>>> = Lazy::new(Default::default); // (key, fingerprint)
    let line = crate::guard::command_line(true).ok_or_else(|| anyhow::anyhow!("no path"))?;
    let hook = vec!["--enable".to_string(), "hooks".into(), "-c".into(), // The space keeps the last quote apart from the closing ones. A check that can't run blocks, too.
        format!("hooks.PreToolUse=[{{matcher='Bash|apply_patch',hooks=[{{type='command',command='''{line} ''',timeout=20,onFailure='block'}}]}}]")];
    for _ in 0..2 {
        let mut args = hook.clone();
        let known = KNOWN.lock().unwrap().clone();
        if let Some((k, h)) = &known { args.extend(["-c".into(), format!("hooks.state={{'{k}'={{trusted_hash='{h}'}}}}")]); }
        let r = ask_with(acc, &args, &[("hooks/list", json!({ "cwds": [crate::db::data_dir().to_string_lossy()] }))]).await?;
        let h = r[0]["data"].as_array().into_iter().flatten().flat_map(|d| d["hooks"].as_array().cloned().unwrap_or_default())
            .find(|h| h["source"] == "sessionFlags" && s(h, "command").trim() == line).ok_or_else(|| anyhow::anyhow!("this Codex version doesn't take it"))?;
        if h["trustStatus"] == "trusted" && b(&h, "enabled") { return Ok(args); }
        *KNOWN.lock().unwrap() = Some((s(&h, "key").replace('\'', ""), s(&h, "currentHash").replace('\'', "")));
    }
    anyhow::bail!("Codex didn't accept it")
}

/// Its usage windows in Otium Code's form.
fn quota(r: &Value) -> Map<String, Value> {
    let mut out = Map::new();
    for k in ["primary", "secondary"] {
        let w = &r["rateLimits"][k];
        let Some(pct) = w["usedPercent"].as_f64() else { continue };
        let name = match w["windowDurationMins"].as_i64() { Some(300) => "five_hour".into(), Some(10_080) => "seven_day".into(), Some(m) if m % 1440 == 0 => format!("{}_days", m / 1440), Some(m) => format!("{}_hours", m / 60), None => k.to_string() };
        out.insert(name, json!({ "utilization": pct / 100.0, "resetsAt": w["resetsAt"].as_i64().map(|t| t * 1000), "live": true }));
    }
    out
}

fn models(r: &Value) -> Vec<Value> {
    r["data"].as_array().cloned().unwrap_or_default().iter().filter(|m| !b(m, "hidden")).map(|m| json!({ "id": os(m, "model").unwrap_or(s(m, "id")), "name": os(m, "displayName").unwrap_or(s(m, "id")), "default": b(m, "isDefault"),
        // "persistent" keeps one turn going for up to a day: not for unattended jobs.
        "efforts": m["supportedReasoningEfforts"].as_array().cloned().unwrap_or_default().iter().map(|e| s(e, "reasoningEffort")).filter(|e| !e.is_empty() && e != "persistent").collect::<Vec<_>>() })).collect()
}

static MODELS: Lazy<Mutex<HashMap<String, Vec<Value>>>> = Lazy::new(Default::default);
static INFO: Lazy<Mutex<HashMap<(String, String), (Instant, Value)>>> = Lazy::new(Default::default);
static ONE: Lazy<tokio::sync::Mutex<()>> = Lazy::new(Default::default);

/// { models, skills } for an account, in a folder (a project can have its own skills). Kept for 10 minutes.
pub async fn info(acc: &Value, cwd: &str) -> R<Value> {
    let key = (s(acc, "id"), cwd.to_string());
    let kept = |k: &(String, String)| INFO.lock().unwrap().get(k).filter(|x| x.0.elapsed() < Duration::from_secs(600)).map(|x| x.1.clone());
    if let Some(v) = kept(&key) { return Ok(v); }
    let _one = ONE.lock().await; // the same question from two places starts Codex once
    if let Some(v) = kept(&key) { return Ok(v); }
    let cwds: Vec<&str> = if cwd.is_empty() { vec![] } else { vec![cwd] };
    let r = ask(acc, &[("model/list", json!({})), ("skills/list", json!({ "cwds": cwds })), ("account/rateLimits/read", json!({}))]).await?;
    let m = models(&r[0]);
    let mut skills: Vec<Value> = r[1]["data"].as_array().cloned().unwrap_or_default().iter().flat_map(|d| d["skills"].as_array().cloned().unwrap_or_default()).filter(|k| b(k, "enabled"))
        .map(|k| json!({ "name": k["name"], "hint": truncate(&os(&k["interface"], "shortDescription").or(os(&k, "shortDescription")).unwrap_or(s(&k, "description")), 90) })).collect();
    skills.dedup_by_key(|k| s(k, "name"));
    let q = quota(&r[2]);
    if !q.is_empty() { accounts::set_quota(&key.0, &Value::Object(q)); }
    let v = json!({ "models": m, "skills": skills });
    if !m.is_empty() { MODELS.lock().unwrap().insert(key.0.clone(), m); INFO.lock().unwrap().insert(key, (Instant::now(), v.clone())); }
    Ok(v)
}

/// Asks for the account's usage now.
pub async fn refresh_usage(acc: &Value) -> R<bool> {
    let r = ask(acc, &[("account/rateLimits/read", json!({}))]).await?;
    let q = quota(&r[0]);
    if q.is_empty() { return Ok(false); } // an API key has no such windows
    let id = s(acc, "id");
    if q.values().all(|x| x["utilization"].as_f64().unwrap_or(0.0) < 1.0) { crate::db::run("UPDATE ai_accounts SET limited_until = NULL WHERE id = ?1 AND limited_until IS NOT NULL", &[&id]); }
    accounts::set_quota(&id, &Value::Object(q));
    Ok(true)
}

/// A name that is certainly Codex's (or certainly not Claude's).
pub fn is_codex_model(m: &str) -> bool { let m = m.to_lowercase(); m.starts_with("gpt") || m.starts_with("codex") || m.starts_with("o1") || m.starts_with("o3") || m.starts_with("o4") }

/// The model a thread asks for on this provider. Each provider has its own choice, so moving to a fallback account never
/// sends one provider's model name to the other.
pub fn model_for(row: &Value, provider: &str) -> Option<String> {
    let old = os(row, "model").filter(|m| !m.trim().is_empty());
    if provider == "codex" { os(row, "codex_model").filter(|m| !m.trim().is_empty()).or(old.filter(|m| is_codex_model(m))) } else { old.filter(|m| !is_codex_model(m)) }
}

/// The model that answers when none is chosen, as far as Codex has said.
pub fn default_model(acc: &str) -> Option<String> { MODELS.lock().unwrap().get(acc)?.iter().find(|m| b(m, "default")).map(|m| s(m, "id")) }

const LEVELS: [&str; 6] = ["low", "medium", "high", "xhigh", "max", "ultra"];
/// The chosen effort, or the nearest lower one the model (Claude: any) knows.
pub fn effort_for(acc: &str, provider: &str, model: Option<&str>, effort: Option<String>) -> Option<String> {
    let e = effort.filter(|e| !e.trim().is_empty())?;
    let known: Vec<String> = if provider == "codex" {
        let all = MODELS.lock().unwrap();
        let m = all.get(acc).and_then(|v| v.iter().find(|m| match model { Some(x) => s(m, "id") == x, None => b(m, "default") }));
        m.and_then(|m| m["efforts"].as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
    } else { LEVELS[..5].iter().map(|x| x.to_string()).collect() };
    if known.is_empty() || known.contains(&e) { return Some(e); }
    let at = LEVELS.iter().position(|x| *x == e)?;
    LEVELS[..at].iter().rev().find(|x| known.iter().any(|k| k == *x)).map(|x| x.to_string())
}

/// Codex's screen commands don't exist in unattended runs: `/skill` becomes its `$skill`, and /review and /init become the
/// request they stand for.
pub fn prompt(text: &str, skills: &[String]) -> String {
    let t = text.trim_start();
    let Some(rest) = t.strip_prefix('/') else { return text.to_string() };
    let (name, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    let more = if args.trim().is_empty() { String::new() } else { format!("\n\n{}", args.trim()) };
    match name {
        n if skills.iter().any(|x| x == n) => format!("${n} {}", args.trim()).trim_end().to_string(),
        "review" => format!("Review the uncommitted changes in this repository (or, if there are none, this branch compared with its base). Report real bugs, risks and missing tests, most serious first, with file and line. Don't change anything.{more}"),
        "init" => format!("Create an AGENTS.md for this repository: how to build, test and run it, its structure and its conventions, from what the code shows. Keep it short. If there is one already, improve it.{more}"),
        _ => text.to_string(),
    }
}
pub async fn skills(acc: &Value, cwd: &str) -> Vec<String> {
    info(acc, cwd).await.ok().and_then(|v| v["skills"].as_array().map(|a| a.iter().map(|k| s(k, "name")).collect())).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn each_provider_keeps_its_own_model() {
        let t = json!({ "model": "opus", "codex_model": "gpt-6-luna" });
        assert_eq!((model_for(&t, "claude"), model_for(&t, "codex")), (Some("opus".into()), Some("gpt-6-luna".into())));
        let t = json!({ "model": "claude-opus-5-6" });
        assert_eq!(model_for(&t, "codex"), None);
        let t = json!({ "model": "gpt-5-codex" }); // chosen before 0.5.0
        assert_eq!((model_for(&t, "claude"), model_for(&t, "codex")), (None, Some("gpt-5-codex".into())));
    }
    #[test]
    fn effort_fits_the_model() {
        MODELS.lock().unwrap().insert("t1".into(), models(&json!({ "data": [{ "model": "a", "isDefault": true, "supportedReasoningEfforts": [{ "reasoningEffort": "low" }, { "reasoningEffort": "xhigh" }, { "reasoningEffort": "persistent" }] }, { "model": "h", "hidden": true }] })));
        let e = |p, m, x: &str| effort_for("t1", p, m, Some(x.into()));
        assert_eq!((e("codex", Some("a"), "max"), e("codex", None, "low"), e("codex", Some("new"), "max"), e("claude", None, "ultra"), e("codex", None, "persistent")), (Some("xhigh".into()), Some("low".into()), Some("max".into()), Some("max".into()), None));
        assert_eq!(default_model("t1"), Some("a".into()));
    }
    #[test]
    fn slash_commands_become_codex_ones() {
        let k = ["imagegen".to_string()];
        assert_eq!(prompt("/imagegen a cat", &k), "$imagegen a cat");
        assert_eq!(prompt("/imagegen", &k), "$imagegen");
        assert!(prompt("/review only api", &k).contains("only api"));
        assert_eq!(prompt("fix /etc/x", &k), "fix /etc/x");
    }
    #[test]
    fn usage_windows() {
        let q = quota(&json!({ "rateLimits": { "primary": { "usedPercent": 4, "windowDurationMins": 300, "resetsAt": 10 }, "secondary": { "usedPercent": 74, "windowDurationMins": 10080, "resetsAt": 20 } } }));
        assert_eq!((q["five_hour"]["utilization"].as_f64(), q["seven_day"]["resetsAt"].as_i64()), (Some(0.04), Some(20_000)));
    }
}
