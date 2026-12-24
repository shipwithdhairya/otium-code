//! Keeping the app healthy: daily database backups and restoring one, the "report a problem" file, the first-time setup
//! checks, and one running copy per data folder.
use crate::{accounts, bus, db, proc};
use crate::util::*;
use once_cell::sync::Lazy;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const KEEP: usize = 7;
const VERSION: &str = env!("CARGO_PKG_VERSION");
fn dir() -> PathBuf { db::data_dir().join("backups") }
/// Only files this module names itself.
fn is_backup(name: &str) -> bool { name.starts_with("agentdeck-") && name.ends_with(".db") && name.chars().all(|c| c.is_ascii_alphanumeric() || "-.".contains(c)) }

pub fn backups() -> Vec<Value> {
    let mut v: Vec<Value> = std::fs::read_dir(dir()).into_iter().flatten().flatten().filter_map(|f| {
        let name = f.file_name().to_string_lossy().to_string();
        let m = f.metadata().ok()?;
        let at = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as i64;
        is_backup(&name).then(|| json!({ "name": name, "size": m.len(), "at": at }))
    }).collect();
    v.sort_by_key(|x| -i(x, "at"));
    v
}

/// A complete copy of the database (tokens in it stay encrypted). Its name says why it was made.
pub fn backup(why: &str) -> R<String> {
    std::fs::create_dir_all(dir())?;
    let name = format!("agentdeck-{}-{why}.db", chrono::Local::now().format("%Y%m%d-%H%M%S"));
    db::copy_to(&dir().join(&name))?;
    // The newest daily ones are kept, and separately the newest of the others.
    for daily in [true, false] {
        for old in backups().iter().filter(|x| s(x, "name").ends_with("-daily.db") == daily).skip(KEEP) { let _ = std::fs::remove_file(dir().join(s(old, "name"))); }
    }
    bus::invalidate("backups");
    Ok(name)
}

pub async fn backup_worker() {
    // Before the first run of a new version, in case it has to be undone.
    let last = db::get_setting("last_version", "");
    if last != VERSION {
        if db::had_data() { if let Err(e) = tokio::task::spawn_blocking(move || backup("before-update")).await.map_err(anyhow::Error::from).and_then(|x| x) { bus::log("warn", format!("Backup failed: {e}")); } }
        db::set_setting("last_version", VERSION);
    }
    loop {
        let newest = backups().iter().filter(|x| s(x, "name").ends_with("-daily.db")).map(|x| i(x, "at")).max().unwrap_or(0);
        if now() - newest > 22 * 3_600_000 {
            match tokio::task::spawn_blocking(|| backup("daily")).await { Ok(Err(e)) => bus::log("error", format!("The daily backup failed: {e}")), Err(e) => bus::log("error", format!("The daily backup failed: {e}")), _ => {} }
        }
        tokio::time::sleep(std::time::Duration::from_secs(1800)).await;
    }
}

/// Marks a backup to be put in place at the next start (the database can't be swapped while it is open).
pub fn restore_next(name: &str) -> R<()> {
    if !is_backup(name) || !dir().join(name).is_file() { anyhow::bail!("Backup not found"); }
    db::check_file(&dir().join(name))?;
    std::fs::write(db::data_dir().join("restore.txt"), name)?;
    Ok(())
}
/// At start, before the database is opened: puts a chosen backup in place and keeps the replaced one as a backup too.
pub fn apply_restore(home: &Path) -> R<()> {
    let mark = home.join("restore.txt");
    let Ok(name) = std::fs::read_to_string(&mark) else { return Ok(()) };
    std::fs::remove_file(&mark)?;
    let from = home.join("backups").join(name.trim());
    if !is_backup(name.trim()) || !from.is_file() { return Ok(()); }
    let db = home.join("agentdeck.db");
    let old = home.join("backups").join(format!("agentdeck-{}-before-restore.db", chrono::Local::now().format("%Y%m%d-%H%M%S")));
    db::fold_wal(&db)?;
    std::fs::rename(&db, &old)?;
    if let Err(e) = std::fs::copy(&from, &db) { std::fs::rename(&old, &db)?; return Err(e.into()); }
    for x in ["agentdeck.db-wal", "agentdeck.db-shm"] { let _ = std::fs::remove_file(home.join(x)); }
    Ok(())
}

/// Whether AgentDeck (this app's first name) is running. A development build has that file name itself.
pub fn first_name_runs() -> bool {
    let old = "agentdeck.exe";
    if std::env::current_exe().ok().and_then(|p| p.file_name().map(|n| n.eq_ignore_ascii_case(old))).unwrap_or(true) { return false; }
    let mut c = std::process::Command::new("tasklist");
    c.args(["/FI", &format!("IMAGENAME eq {old}"), "/FO", "CSV", "/NH"]);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000); // no console window
    c.output().map(|o| String::from_utf8_lossy(&o.stdout).to_lowercase().contains(old)).unwrap_or(false)
}
/// A plain Windows message, for when the app's own window can't open.
pub fn message(text: &str) {
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        extern "system" { fn MessageBoxW(window: isize, text: *const u16, title: *const u16, kind: u32) -> i32; }
        let wide = |x: &str| x.encode_utf16().chain([0]).collect::<Vec<u16>>();
        unsafe { MessageBoxW(0, wide(text).as_ptr(), wide("Otium Code").as_ptr(), 0x40); }
    }
    #[cfg(not(windows))]
    eprintln!("{text}");
}

/// Held while the app runs. None: another copy already uses this data folder (it is asked to come to the front).
pub fn only_one(home: &Path) -> R<Option<std::fs::File>> {
    std::fs::create_dir_all(home)?;
    let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(home.join("app.lock"))?;
    match f.try_lock() {
        Ok(()) => { let _ = std::fs::remove_file(home.join("show")); Ok(Some(f)) }
        Err(std::fs::TryLockError::WouldBlock) => { std::fs::write(home.join("show"), "")?; Ok(None) }
        Err(std::fs::TryLockError::Error(e)) => Err(e.into()),
    }
}
/// Brings the window forward when the app was started a second time.
pub async fn show_worker(app: tauri::AppHandle) {
    use tauri::Manager;
    let mark = db::data_dir().join("show");
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        if !mark.exists() { continue; }
        let _ = std::fs::remove_file(&mark);
        if let Some(w) = app.get_webview_window("main") { let _ = w.unminimize(); let _ = w.show(); let _ = w.set_focus(); }
    }
}

// ---------- report a problem ----------

/// Takes out what a stranger shouldn't see: tokens, e-mail addresses, web addresses' hosts and paths, ticket keys, user folders.
fn redact(t: &str) -> String {
    static RULES: Lazy<Vec<(regex::Regex, &'static str)>> = Lazy::new(|| [
        (r"(?i)\b(bearer|basic)\s+[A-Za-z0-9._~+/=-]{8,}", "$1 [token]"),
        (r"\b(sk-|ghp_|gho_|github_pat_|glpat-|xox[abp]-|ATATT|ATCTT|AKIA|ASIA|eyJ)[A-Za-z0-9._=/+-]{8,}", "[token]"),
        (r"[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}(:\S+)?", "[address]"),
        (r"(?i)\bhttps?://[^\s)\]>,'\x22]+", "[link]"),
        (r"(?i)\b[a-z]:[\\/][^\s:'\x22)]*(?:[ ][^\s:'\x22)\\/]*[\\/][^\s:'\x22)]*)*", "[path]"),
        (r"\b[A-Z][A-Z0-9]{1,9}-\d+\b", "[ticket]"),
        (r"\b[A-Za-z0-9_-]{40,}\b", "[id]"),
    ].iter().map(|(a, b)| (regex::Regex::new(a).unwrap(), *b)).collect());
    RULES.iter().fold(t.to_string(), |t, (re, to)| re.replace_all(&t, *to).to_string())
}
/// Names from the user's own setup, longest first, so they can be taken out as well.
fn names() -> Vec<String> {
    let mut v: Vec<String> = ["ai_accounts", "atlassian_accounts", "git_accounts", "cloud_accounts", "repos", "pipelines"].iter().flat_map(|t| db::all(&format!("SELECT label FROM {t}"), &[])).map(|r| s(&r, "label"))
        .chain(db::all("SELECT slug FROM repos", &[]).iter().flat_map(|r| s(r, "slug").split('/').map(String::from).collect::<Vec<_>>()))
        .chain(db::all("SELECT display_name FROM atlassian_accounts", &[]).iter().map(|r| s(r, "display_name")))
        .chain(db::all("SELECT title FROM jobs", &[]).iter().map(|r| s(r, "title"))).chain(std::env::var("USERNAME").ok()).chain(std::env::var("COMPUTERNAME").ok())
        .map(|x| x.trim().to_string()).filter(|x| x.chars().count() > 3).collect();
    v.sort_by_key(|x| std::cmp::Reverse(x.len()));
    v.dedup();
    v
}

async fn version_of(exe: &str) -> Option<String> {
    let r = proc::capture(exe, &["--version".into()], &vec![], None, None, 20).await;
    (r.code == 0).then(|| r.out.lines().next().unwrap_or("").trim().to_string())
}

/// The report as text, for the user to read before sending it anywhere.
pub async fn report() -> String {
    let (git, claude, codex) = tokio::join!(version_of("git"), async { version_of(&accounts::cli_path("claude")).await }, async { version_of(&accounts::cli_path("codex")).await });
    let count = |t: &str| db::get(&format!("SELECT COUNT(*) AS n FROM {t}"), &[]).map(|r| i(&r, "n")).unwrap_or(0);
    let hide = names();
    let clean = |t: &str| { let t = hide.iter().fold(t.to_string(), |t, n| t.replace(n.as_str(), "[name]")); redact(&t) };
    let time = |ms: i64| chrono::DateTime::from_timestamp_millis(ms).map(|d| d.format("%Y-%m-%d %H:%M:%S UTC").to_string()).unwrap_or_default();
    let mut o = format!("Otium Code problem report\nMade: {}\nVersion: {VERSION}\nWindows: {}\nGit: {}\nClaude Code: {}\nCodex: {}\n", time(now()),
        std::env::consts::ARCH, git.unwrap_or("not found".into()), claude.unwrap_or("not found".into()), codex.unwrap_or("not found".into()));
    o += &format!("AI accounts: {} · Atlassian: {} · Git: {} · Cloud: {} · Repositories: {} · Projects: {} · Jobs: {} · Threads: {}\n", count("ai_accounts"), count("atlassian_accounts"), count("git_accounts"), count("cloud_accounts"), count("repos"), count("pipelines"), count("jobs"), count("threads"));
    o += "\nSettings\n";
    for k in ["poll_seconds", "usage_threshold", "max_parallel_jobs", "default_limit_minutes", "chat_auto_fallback", "jira_comment_updates", "theme", "clean_env", "codex_network", "summary_hour"] { o += &format!("  {k} = {}\n", db::get_setting(k, "(default)")); }
    o += "\nJobs that failed (newest 20)\n";
    for j in db::all("SELECT type, error, finished_at FROM jobs WHERE status = 'failed' ORDER BY finished_at DESC LIMIT 20", &[]) { o += &format!("  {} {}: {}\n", time(i(&j, "finished_at")), s(&j, "type"), clean(&clip(&s(&j, "error"), 600)).replace('\n', "\n    ")); }
    o += "\nActivity log (newest last)\n";
    for l in bus::logs() { o += &format!("  {} [{}] {}\n", time(i(&l, "at")), s(&l, "level"), clean(&clip(&s(&l, "text"), 600)).replace('\n', "\n    ")); }
    o
}

// ---------- first-time setup ----------
fn git_ok(v: &str) -> bool {
    let mut n = v.split(|c: char| !c.is_ascii_digit()).filter(|x| !x.is_empty()).filter_map(|x| x.parse::<u32>().ok());
    (n.next().unwrap_or(0), n.next().unwrap_or(0)) >= (2, 40)
}
pub async fn setup() -> Value {
    let (git, claude, codex) = tokio::join!(version_of("git"), async { version_of(&accounts::cli_path("claude")).await }, async { version_of(&accounts::cli_path("codex")).await });
    json!({ "git": git, "gitOk": git.as_deref().is_some_and(git_ok), "claude": claude, "codex": codex, "secretsLost": db::get_setting("secrets_lost", "") == "1" })
}

// ---------- updates ----------
/// Set when a release is built (see docs/RELEASING.md). Without them the app doesn't look for updates.
const UPDATE_URL: Option<&str> = option_env!("AGENTDECK_UPDATE_URL");
const UPDATE_KEY: Option<&str> = option_env!("AGENTDECK_UPDATE_KEY");
fn updater() -> R<Option<tauri_plugin_updater::Updater>> {
    use tauri_plugin_updater::UpdaterExt;
    let (Some(url), Some(key), Some(app)) = (UPDATE_URL.filter(|x| !x.is_empty()), UPDATE_KEY.filter(|x| !x.is_empty()), bus::app()) else { return Ok(None) };
    Ok(Some(app.updater_builder().pubkey(key).endpoints(vec![url.parse()?])?.build()?))
}
pub async fn check_update() -> R<Value> {
    let Some(u) = updater()? else { return Ok(json!({ "enabled": false })) };
    Ok(match u.check().await? { Some(x) => json!({ "enabled": true, "version": x.version, "notes": x.body }), None => json!({ "enabled": true }) })
}
/// Downloads, checks the signature, installs and restarts. Not while an agent works.
pub async fn install_update() -> R<()> {
    if db::get("SELECT 1 AS x FROM jobs WHERE status = 'running'", &[]).is_some() || db::get("SELECT 1 AS x FROM threads WHERE status = 'running'", &[]).is_some() { anyhow::bail!("An agent is working. Update when it has finished."); }
    let x = updater()?.ok_or_else(|| anyhow::anyhow!("This build has no update address"))?.check().await?.ok_or_else(|| anyhow::anyhow!("You have the latest version"))?;
    tokio::task::spawn_blocking(|| backup("before-update")).await??;
    x.download_and_install(|_, _| {}, || {}).await?;
    if let Some(app) = bus::app() { app.restart(); }
    Ok(())
}
/// Tells the user once per new version.
pub async fn update_worker() {
    if UPDATE_URL.is_none() { return; }
    tokio::time::sleep(std::time::Duration::from_secs(30)).await;
    loop {
        if let Ok(v) = check_update().await {
            if let Some(n) = os(&v, "version") { if db::get_setting("update_told", "") != n { db::set_setting("update_told", &n); bus::emit(json!({ "type": "notify", "page": "settings", "title": "Update Available", "text": format!("Otium Code {n} is ready to install") })); } }
        }
        tokio::time::sleep(std::time::Duration::from_secs(6 * 3600)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reports_hold_no_private_data() {
        let t = redact("PAY-483: push to https://bitbucket.org/acme/pay failed for sam@acme.com in C:\\Users\\Sam Rivera\\code\\pay with Bearer abcdefghijkl and ghp_abcdefghijklmnop1234, git@bitbucket.org:acme/pay.git");
        for x in ["PAY-483", "acme", "sam@", "Rivera", "abcdefghijkl", "bitbucket"] { assert!(!t.contains(x), "{x} in: {t}"); }
        assert!(t.contains("failed for") && t.contains("push to"), "{t}");
        assert!(redact("git push failed: error: failed to push some refs").contains("failed to push some refs"));
    }
    #[test]
    fn git_versions() { assert!(git_ok("git version 2.52.0.windows.1") && git_ok("git version 2.40.1") && !git_ok("git version 2.39.3") && !git_ok("")); }
    #[test]
    #[ignore] // shows a window: run while AgentDeck runs
    fn old_app_is_noticed() { println!("old app runs: {}", first_name_runs()); message("Test message. It closes by itself."); }
    #[test]
    fn only_own_backups() { assert!(is_backup("agentdeck-20261223-090000-daily.db") && !is_backup("agentdeck-..\\x.db") && !is_backup("other.db")); }
}
