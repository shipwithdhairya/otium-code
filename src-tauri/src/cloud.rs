//! Cloud accounts where projects are deployed. Linked to repos; agents working on a repo get exactly those
//! accounts: AWS as named profiles in a private config, GCP / Azure via environment variables.
use crate::bus;
use crate::db::{self, data_dir};
use crate::proc::{self, EnvEdits};
use crate::secrets::{dec, encrypt};
use crate::util::*;
use serde_json::{json, Value};
use std::path::PathBuf;

pub fn list() -> Vec<Value> { db::all("SELECT * FROM cloud_accounts ORDER BY created_at", &[]) }
pub fn get(id: &str) -> Option<Value> { db::get("SELECT * FROM cloud_accounts WHERE id = ?1", &[&id]) }
pub fn public(c: &Value) -> Value {
    let mut v = c.clone();
    let o = v.as_object_mut().unwrap();
    o.insert("has_secret".into(), json!(c["secret"].is_string()));
    o.remove("secret");
    v
}
fn changed() { bus::invalidate("accounts"); bus::invalidate("graph"); }

pub fn create(i: &Value) -> Value {
    let id = uid("cloud_");
    let provider = s(i, "provider");
    let mode = os(i, "mode").unwrap_or(match provider.as_str() { "aws" => "profile", "gcp" => "adc", _ => "cli" }.into());
    let secret = if i["secret_value"].is_object() { Some(encrypt(&i["secret_value"].to_string())) } else { None };
    db::run("INSERT INTO cloud_accounts(id, provider, label, mode, profile_name, region, account_ref, environment, allow_writes, secret, created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
        &[&id, &provider, &s(i, "label"), &mode, &os(i, "profile_name"), &os(i, "region"), &os(i, "account_ref"), &os(i, "environment"), &(b(i, "allow_writes") as i64), &secret, &now()]);
    changed();
    public(&get(&id).unwrap())
}

pub fn update(id: &str, p: &Value) -> R<()> {
    get(id).ok_or_else(|| anyhow::anyhow!("Cloud account not found"))?;
    for k in ["label", "mode", "profile_name", "region", "account_ref", "environment"] {
        if has(p, k) { db::run(&format!("UPDATE cloud_accounts SET {k} = ?1 WHERE id = ?2"), &[&os(p, k), &id]); }
    }
    if has(p, "allow_writes") { db::run("UPDATE cloud_accounts SET allow_writes = ?1 WHERE id = ?2", &[&(b(p, "allow_writes") as i64), &id]); }
    if p["secret_value"].is_object() { db::run("UPDATE cloud_accounts SET secret = ?1 WHERE id = ?2", &[&encrypt(&p["secret_value"].to_string()), &id]); }
    crate::warm::let_go_all();
    changed();
    Ok(())
}

pub fn delete(id: &str) {
    db::run("DELETE FROM cloud_accounts WHERE id = ?1", &[&id]);
    crate::warm::let_go_all();
    for t in ["repos", "threads"] {
        for r in db::all(&format!("SELECT id, cloud_ids FROM {t}"), &[]) {
            let list = ids(&s(&r, "cloud_ids"));
            if list.iter().any(|x| x == id) {
                let next: Vec<String> = list.into_iter().filter(|x| x != id).collect();
                db::run(&format!("UPDATE {t} SET cloud_ids = ?1 WHERE id = ?2"), &[&serde_json::to_string(&next).unwrap(), &s(&r, "id")]);
            }
        }
    }
    changed();
}

// ---------- AWS ini handling ----------
type Ini = Vec<(String, Vec<(String, String)>)>;

fn parse_ini(text: &str) -> Ini {
    let mut out: Ini = vec![];
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') { continue; }
        if line.starts_with('[') && line.ends_with(']') { out.push((line[1..line.len() - 1].trim().to_string(), vec![])); continue; }
        if let (Some((k, v)), Some(last)) = (line.split_once('='), out.last_mut()) { last.1.push((k.trim().to_string(), v.trim().to_string())); }
    }
    out
}
fn write_ini(ini: &Ini) -> String {
    ini.iter().map(|(sec, kv)| format!("[{sec}]\n{}", kv.iter().map(|(k, v)| format!("{k} = {v}")).collect::<Vec<_>>().join("\n"))).collect::<Vec<_>>().join("\n\n") + "\n"
}
fn section<'a>(ini: &'a Ini, name: &str) -> Option<&'a Vec<(String, String)>> { ini.iter().find(|(n, _)| n == name).map(|(_, kv)| kv) }
fn val(kv: &[(String, String)], k: &str) -> Option<String> { kv.iter().find(|(a, _)| a == k).map(|(_, v)| v.clone()) }
fn set_section(ini: &mut Ini, name: &str, kv: Vec<(String, String)>) {
    if let Some(e) = ini.iter_mut().find(|(n, _)| n == name) { e.1 = kv; } else { ini.push((name.to_string(), kv)); }
}

fn aws_dir() -> PathBuf {
    std::env::var("AWS_CONFIG_FILE").ok().and_then(|f| PathBuf::from(f).parent().map(|p| p.to_path_buf()))
        .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".aws"))
}
fn read_user(file: &str) -> Ini { parse_ini(&std::fs::read_to_string(aws_dir().join(file)).unwrap_or_default()) }

pub fn local_aws_profiles() -> Value {
    let cfg = read_user("config");
    let creds = read_user("credentials");
    let mut names: Vec<String> = vec![];
    for (sec, _) in &cfg {
        let n = if sec == "default" { "default".to_string() } else if let Some(x) = sec.strip_prefix("profile ") { x.trim().to_string() } else { continue };
        if !names.contains(&n) { names.push(n); }
    }
    for (sec, _) in &creds { if !names.contains(sec) { names.push(sec.clone()); } }
    Value::Array(names.into_iter().map(|n| {
        let key = if n == "default" { "default".to_string() } else { format!("profile {n}") };
        let sec = section(&cfg, &key).cloned().unwrap_or_default();
        json!({ "name": n, "region": val(&sec, "region"), "sso": val(&sec, "sso_session").is_some() || val(&sec, "sso_start_url").is_some(), "role": val(&sec, "role_arn") })
    }).collect())
}

pub fn profile_name(c: &Value) -> String {
    if s(c, "mode") == "profile" { if let Some(p) = os(c, "profile_name") { return p; } }
    format!("agentdeck-{}", slugify(&s(c, "label"), 40))
}

/// Copy a user profile and its dependencies (source_profile chain, sso-session) into the private config.
fn copy_profile(name: &str, ucfg: &Ini, ucred: &Ini, ocfg: &mut Ini, ocred: &mut Ini, seen: &mut Vec<String>) {
    if seen.iter().any(|x| x == name) { return; }
    seen.push(name.to_string());
    let key = if name == "default" { "default".to_string() } else { format!("profile {name}") };
    if let Some(sec) = section(ucfg, &key).cloned() {
        set_section(ocfg, &key, sec.clone());
        if let Some(sso) = val(&sec, "sso_session") {
            let sk = format!("sso-session {sso}");
            if let Some(ss) = section(ucfg, &sk).cloned() { set_section(ocfg, &sk, ss); }
        }
        if let Some(src) = val(&sec, "source_profile") { copy_profile(&src, ucfg, ucred, ocfg, ocred, seen); }
    }
    if let Some(cr) = section(ucred, name).cloned() { set_section(ocred, name, cr); }
}

const STRIP: &[&str] = &["AWS_ACCESS_KEY_ID", "AWS_SECRET_ACCESS_KEY", "AWS_SESSION_TOKEN", "AWS_PROFILE", "AWS_DEFAULT_PROFILE", "AWS_REGION",
    "AWS_DEFAULT_REGION", "AWS_CONFIG_FILE", "AWS_SHARED_CREDENTIALS_FILE", "GOOGLE_APPLICATION_CREDENTIALS", "CLOUDSDK_CORE_PROJECT",
    "CLOUDSDK_AUTH_CREDENTIAL_FILE_OVERRIDE", "GOOGLE_CLOUD_PROJECT", "AZURE_CLIENT_ID", "AZURE_CLIENT_SECRET", "AZURE_TENANT_ID", "AZURE_SUBSCRIPTION_ID"];

pub struct Ctx { pub env: EnvEdits, pub note: String }

fn private_file(path: &PathBuf, content: &str) {
    let _ = std::fs::write(path, content);
}

fn scope_dir(scope: &str) -> std::path::PathBuf {
    data_dir().join("cloud").join(scope.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect::<String>())
}
/// Removes the credential files made for a thread's run. The next run makes them again.
pub fn forget(scope: &str) {
    clear(&scope_dir(scope));
}
fn clear(dir: &std::path::Path) { for f in ["credentials", "config", "gcp-key.json"] { let _ = std::fs::remove_file(dir.join(f)); } }
/// At start-up, before any run: what a crash or an older version left behind.
pub fn forget_all() {
    for d in std::fs::read_dir(data_dir().join("cloud")).into_iter().flatten().flatten() { clear(&d.path()); }
}
/// Removes a run's credential files however the run ends.
pub struct Forget(pub String);
impl Drop for Forget { fn drop(&mut self) { forget(&self.0); } }

/// Env edits + a prompt note for a set of cloud accounts. Inherited cloud credentials are always removed,
/// so an agent only ever sees what was linked.
pub fn context(cloud_ids: &[String], scope: &str) -> Ctx {
    let mut env: EnvEdits = STRIP.iter().map(|k| (k.to_string(), None)).collect();
    let accounts: Vec<Value> = cloud_ids.iter().filter_map(|i| get(i)).collect();
    if accounts.is_empty() {
        // No cloud linked: point AWS at an empty config so the user's default profile isn't silently used.
        let dir = data_dir().join("cloud").join("_none");
        let _ = std::fs::create_dir_all(&dir);
        for f in ["config", "credentials"] { if !dir.join(f).exists() { private_file(&dir.join(f), ""); } }
        env.push(("AWS_CONFIG_FILE".into(), Some(dir.join("config").to_string_lossy().into())));
        env.push(("AWS_SHARED_CREDENTIALS_FILE".into(), Some(dir.join("credentials").to_string_lossy().into())));
        return Ctx { env, note: String::new() };
    }
    let dir = scope_dir(scope);
    let _ = std::fs::create_dir_all(&dir);
    let mut lines: Vec<String> = vec![];
    let ro = |c: &Value| if b(c, "allow_writes") { String::new() } else { " — READ-ONLY: inspect (logs, describe, list, get) but never create, modify or delete resources".to_string() };
    let tag = |c: &Value| os(c, "environment").map(|e| format!(" [{e}]")).unwrap_or_default();

    let aws: Vec<&Value> = accounts.iter().filter(|c| s(c, "provider") == "aws").collect();
    if !aws.is_empty() {
        let (ucfg, ucred) = (read_user("config"), read_user("credentials"));
        let (mut ocfg, mut ocred): (Ini, Ini) = (vec![], vec![]);
        for c in &aws {
            let name = profile_name(c);
            let key = if name == "default" { "default".to_string() } else { format!("profile {name}") };
            if s(c, "mode") == "profile" && os(c, "profile_name").is_some() {
                copy_profile(&name, &ucfg, &ucred, &mut ocfg, &mut ocred, &mut vec![]);
            } else if let Ok(k) = serde_json::from_str::<Value>(&dec(c, "secret")) {
                let mut cr = vec![("aws_access_key_id".to_string(), s(&k, "accessKeyId")), ("aws_secret_access_key".to_string(), s(&k, "secretAccessKey"))];
                if let Some(t) = os(&k, "sessionToken") { cr.push(("aws_session_token".into(), t)); }
                set_section(&mut ocred, &name, cr);
                set_section(&mut ocfg, &key, vec![]);
            }
            let mut sec = section(&ocfg, &key).cloned().unwrap_or_default();
            if let Some(r) = os(c, "region") { sec.retain(|(k, _)| k != "region"); sec.push(("region".into(), r)); }
            set_section(&mut ocfg, &key, sec);
            lines.push(format!("- AWS \"{}\"{}{}{}: use `--profile {name}`{}", s(c, "label"), tag(c),
                os(c, "account_ref").map(|a| format!(" account {a}")).unwrap_or_default(), os(c, "region").map(|r| format!(" region {r}")).unwrap_or_default(), ro(c)));
        }
        private_file(&dir.join("config"), &write_ini(&ocfg));
        private_file(&dir.join("credentials"), &write_ini(&ocred));
        env.push(("AWS_CONFIG_FILE".into(), Some(dir.join("config").to_string_lossy().into())));
        env.push(("AWS_SHARED_CREDENTIALS_FILE".into(), Some(dir.join("credentials").to_string_lossy().into())));
        env.push(("AWS_PROFILE".into(), Some(profile_name(aws[0]))));
        if let Some(r) = os(aws[0], "region") { env.push(("AWS_REGION".into(), Some(r.clone()))); env.push(("AWS_DEFAULT_REGION".into(), Some(r))); }
    }

    for (n, c) in accounts.iter().filter(|c| s(c, "provider") == "gcp").enumerate() {
        if n == 0 {
            if s(c, "mode") == "key" {
                if let Ok(k) = serde_json::from_str::<Value>(&dec(c, "secret")) {
                    let f = dir.join("gcp-key.json");
                    private_file(&f, &k["key"].to_string());
                    env.push(("GOOGLE_APPLICATION_CREDENTIALS".into(), Some(f.to_string_lossy().into())));
                    env.push(("CLOUDSDK_AUTH_CREDENTIAL_FILE_OVERRIDE".into(), Some(f.to_string_lossy().into())));
                }
            }
            if let Some(p) = os(c, "account_ref") { env.push(("CLOUDSDK_CORE_PROJECT".into(), Some(p.clone()))); env.push(("GOOGLE_CLOUD_PROJECT".into(), Some(p))); }
        }
        let proj = os(c, "account_ref").unwrap_or("?".into());
        lines.push(format!("- GCP \"{}\"{} project {proj}{}{}", s(c, "label"), tag(c), if n == 0 { " (active via env)".to_string() } else { format!(" (use --project {proj})") }, if b(c, "allow_writes") { "" } else { " — READ-ONLY" }));
    }

    for (n, c) in accounts.iter().filter(|c| s(c, "provider") == "azure").enumerate() {
        if n == 0 {
            if s(c, "mode") == "sp" {
                if let Ok(k) = serde_json::from_str::<Value>(&dec(c, "secret")) {
                    env.push(("AZURE_CLIENT_ID".into(), Some(s(&k, "clientId"))));
                    env.push(("AZURE_CLIENT_SECRET".into(), Some(s(&k, "clientSecret"))));
                    env.push(("AZURE_TENANT_ID".into(), Some(s(&k, "tenantId"))));
                }
            }
            if let Some(sub) = os(c, "account_ref") { env.push(("AZURE_SUBSCRIPTION_ID".into(), Some(sub))); }
        }
        let sub = os(c, "account_ref").unwrap_or("?".into());
        lines.push(format!("- Azure \"{}\"{} subscription {sub}{}{}", s(c, "label"), tag(c), if n == 0 { " (active)".to_string() } else { format!(" (use --subscription {sub})") }, if b(c, "allow_writes") { "" } else { " — READ-ONLY" }));
    }

    let note = format!("<cloud_accounts>\nThis project is deployed to the following cloud accounts, which you may use for investigation (logs, metrics, config, deployed versions):\n{}\nNever print secrets or credentials.\n</cloud_accounts>", lines.join("\n"));
    Ctx { env, note }
}

/// Verify credentials. AWS: `sts get-caller-identity` (read-only).
pub async fn test(id: &str) -> R<String> {
    let c = get(id).ok_or_else(|| anyhow::anyhow!("Cloud account not found"))?;
    match s(&c, "provider").as_str() {
        "aws" => {
            let _gone = Forget(format!("test-{id}"));
            let ctx = context(&[id.to_string()], &_gone.0);
            let r = proc::capture("aws", &["sts".into(), "get-caller-identity".into(), "--output".into(), "json".into(), "--profile".into(), profile_name(&c)], &ctx.env, None, None, 30).await;
            if r.code != 0 { anyhow::bail!("{}", truncate(r.err.trim(), 600)); }
            let out: Value = serde_json::from_str(&r.out)?;
            if os(&c, "account_ref").is_none() { db::run("UPDATE cloud_accounts SET account_ref = ?1 WHERE id = ?2", &[&s(&out, "Account"), &id]); }
            changed();
            Ok(format!("AWS account {} as {}", s(&out, "Account"), s(&out, "Arn")))
        }
        "gcp" => {
            if s(&c, "mode") == "key" {
                let k: Value = serde_json::from_str(&dec(&c, "secret")).unwrap_or(Value::Null);
                return Ok(format!("Service account {} · project {}", s(&k["key"], "client_email"), os(&c, "account_ref").unwrap_or("?".into())));
            }
            Ok(format!("Uses your gcloud login · project {}", os(&c, "account_ref").unwrap_or("?".into())))
        }
        _ => {
            if s(&c, "mode") == "sp" {
                let k: Value = serde_json::from_str(&dec(&c, "secret")).unwrap_or(Value::Null);
                return Ok(format!("Service principal {} · subscription {}", s(&k, "clientId"), os(&c, "account_ref").unwrap_or("?".into())));
            }
            Ok(format!("Uses your az login · subscription {}", os(&c, "account_ref").unwrap_or("?".into())))
        }
    }
}
