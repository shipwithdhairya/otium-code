//! SQLite storage. One connection behind a mutex; never held across an await.
use once_cell::sync::OnceCell;
use rusqlite::{types::ValueRef, Connection, ToSql};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

static DB: OnceCell<Mutex<Connection>> = OnceCell::new();
static DATA_DIR: OnceCell<PathBuf> = OnceCell::new();

pub fn data_dir() -> &'static Path {
    DATA_DIR.get().expect("data dir not initialised")
}

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS ai_accounts (
  id TEXT PRIMARY KEY, provider TEXT NOT NULL, label TEXT NOT NULL, home_dir TEXT NOT NULL,
  auth_mode TEXT NOT NULL DEFAULT 'login', secret TEXT, model TEXT, limited_until INTEGER,
  quota_json TEXT, quota_at INTEGER, created_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS atlassian_accounts (
  id TEXT PRIMARY KEY, label TEXT NOT NULL, site_url TEXT NOT NULL, email TEXT NOT NULL, secret TEXT NOT NULL,
  account_id TEXT, display_name TEXT, poll_enabled INTEGER NOT NULL DEFAULT 1, last_poll_at INTEGER,
  last_poll_error TEXT, created_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS git_accounts (
  id TEXT PRIMARY KEY, provider TEXT NOT NULL, label TEXT NOT NULL, base_url TEXT, api_user TEXT,
  git_user TEXT NOT NULL, secret TEXT NOT NULL, author_name TEXT, author_email TEXT, created_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS repos (
  id TEXT PRIMARY KEY, label TEXT NOT NULL, git_account_id TEXT, slug TEXT NOT NULL, clone_url TEXT,
  local_path TEXT NOT NULL, base_branch TEXT NOT NULL DEFAULT 'main', cloud_ids TEXT NOT NULL DEFAULT '[]',
  created_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS cloud_accounts (
  id TEXT PRIMARY KEY, provider TEXT NOT NULL, label TEXT NOT NULL, mode TEXT NOT NULL, profile_name TEXT,
  region TEXT, account_ref TEXT, environment TEXT, allow_writes INTEGER NOT NULL DEFAULT 0, secret TEXT,
  created_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS pipelines (
  id TEXT PRIMARY KEY, label TEXT NOT NULL, atlassian_account_id TEXT, repo_id TEXT,
  ai_chain TEXT NOT NULL DEFAULT '[]', watch_jira INTEGER NOT NULL DEFAULT 1,
  watch_jira_comments INTEGER NOT NULL DEFAULT 1, watch_confluence INTEGER NOT NULL DEFAULT 0,
  watch_pr_comments INTEGER NOT NULL DEFAULT 1, jql_filter TEXT, auto_start INTEGER NOT NULL DEFAULT 1,
  permission_mode TEXT NOT NULL DEFAULT 'edits', instructions TEXT, enabled INTEGER NOT NULL DEFAULT 1,
  baselined INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS graph_layout (node_id TEXT PRIMARY KEY, x REAL NOT NULL, y REAL NOT NULL);
CREATE TABLE IF NOT EXISTS threads (
  id TEXT PRIMARY KEY, title TEXT NOT NULL, ai_account_id TEXT, cwd TEXT, session_id TEXT, session_provider TEXT,
  permission_mode TEXT NOT NULL DEFAULT 'edits', status TEXT NOT NULL DEFAULT 'idle', job_id TEXT,
  cloud_ids TEXT NOT NULL DEFAULT '[]', created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS messages (
  id INTEGER PRIMARY KEY AUTOINCREMENT, thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
  role TEXT NOT NULL, kind TEXT NOT NULL, content TEXT NOT NULL, ai_account_id TEXT, created_at INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS messages_thread ON messages(thread_id, id);
CREATE TABLE IF NOT EXISTS jobs (
  id TEXT PRIMARY KEY, pipeline_id TEXT, type TEXT NOT NULL, source_key TEXT NOT NULL, issue_key TEXT,
  title TEXT NOT NULL, url TEXT, payload TEXT NOT NULL DEFAULT '{}', status TEXT NOT NULL, position REAL NOT NULL,
  thread_id TEXT, branch TEXT, pr_url TEXT, pr_id TEXT, ai_account_id TEXT, error TEXT, created_at INTEGER NOT NULL,
  started_at INTEGER, finished_at INTEGER);
CREATE INDEX IF NOT EXISTS jobs_status ON jobs(status, position);
CREATE TABLE IF NOT EXISTS work_items (
  key TEXT PRIMARY KEY, pipeline_id TEXT NOT NULL, issue_key TEXT NOT NULL, branch TEXT, worktree TEXT,
  pr_url TEXT, pr_id TEXT, pr_state TEXT, thread_id TEXT, updated_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS ticket_prs (
  repo_id TEXT NOT NULL, pr_id TEXT NOT NULL, pipeline_id TEXT NOT NULL, issue_key TEXT NOT NULL, pr_url TEXT, state TEXT, created_at INTEGER, PRIMARY KEY(repo_id, pr_id));
CREATE TABLE IF NOT EXISTS pr_watch (
  key TEXT PRIMARY KEY, pipeline_id TEXT, issue_key TEXT, repo_id TEXT, pr_id TEXT, pr_url TEXT, state TEXT, comments INTEGER NOT NULL DEFAULT 0,
  unread INTEGER NOT NULL DEFAULT 0, last_comment_at TEXT, last_author TEXT, checked_at INTEGER, approved INTEGER, approvers TEXT);
CREATE TABLE IF NOT EXISTS review_comments (
  id TEXT PRIMARY KEY, work_key TEXT NOT NULL, repo_id TEXT NOT NULL, path TEXT, side TEXT, line INTEGER, code TEXT,
  body TEXT NOT NULL, author TEXT NOT NULL, state TEXT NOT NULL, created_at INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS review_comments_work ON review_comments(work_key);
CREATE TABLE IF NOT EXISTS inbox (
  id TEXT PRIMARY KEY, pipeline_id TEXT NOT NULL, issue_key TEXT NOT NULL, kind TEXT NOT NULL, repo_id TEXT, title TEXT, url TEXT, priority TEXT,
  payload TEXT NOT NULL, comment TEXT NOT NULL, code TEXT, state TEXT NOT NULL, job_id TEXT, created_at INTEGER NOT NULL, decided_at INTEGER);
CREATE INDEX IF NOT EXISTS inbox_state ON inbox(state, pipeline_id, issue_key);
CREATE TABLE IF NOT EXISTS audit (id INTEGER PRIMARY KEY AUTOINCREMENT, at INTEGER NOT NULL, actor TEXT NOT NULL, action TEXT NOT NULL, target TEXT, detail TEXT);
CREATE TABLE IF NOT EXISTS evidence (id INTEGER PRIMARY KEY AUTOINCREMENT, work_key TEXT NOT NULL, kind TEXT NOT NULL, data TEXT NOT NULL, created_at INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS evidence_work ON evidence(work_key);
CREATE TABLE IF NOT EXISTS skill_scans (id TEXT PRIMARY KEY, source TEXT NOT NULL, commit_sha TEXT, verdict TEXT NOT NULL, items TEXT NOT NULL, elsewhere TEXT NOT NULL, files TEXT NOT NULL, created_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS skill_installs (id TEXT PRIMARY KEY, source TEXT NOT NULL, commit_sha TEXT, account_id TEXT NOT NULL, kind TEXT NOT NULL, name TEXT NOT NULL, path TEXT NOT NULL, files TEXT NOT NULL, verdict TEXT NOT NULL, created_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS skill_seen (path TEXT PRIMARY KEY, name TEXT NOT NULL, place TEXT NOT NULL, digest TEXT NOT NULL, stamp TEXT NOT NULL, verdict TEXT NOT NULL, findings TEXT NOT NULL, news INTEGER NOT NULL DEFAULT 0, allowed TEXT, first_at INTEGER NOT NULL, checked_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS skill_files (path TEXT PRIMARY KEY, rules TEXT NOT NULL, files TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS skill_reviews (digest TEXT PRIMARY KEY, account TEXT NOT NULL, provider TEXT NOT NULL, verdict TEXT NOT NULL, summary TEXT NOT NULL, concerns TEXT NOT NULL, missed TEXT NOT NULL, created_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS seen_items (scope TEXT NOT NULL, key TEXT NOT NULL, created_at INTEGER NOT NULL, PRIMARY KEY (scope, key));
CREATE TABLE IF NOT EXISTS logs (id INTEGER PRIMARY KEY AUTOINCREMENT, at INTEGER NOT NULL, level TEXT NOT NULL, text TEXT NOT NULL);
"#;

pub fn init(dir: PathBuf) -> anyhow::Result<()> {
    std::fs::create_dir_all(&dir)?;
    let file = dir.join("agentdeck.db");
    let new = !file.exists();
    let conn = Connection::open(&file)?;
    // The agents' tools are other processes writing to the same file: wait for each other instead of failing.
    conn.busy_timeout(std::time::Duration::from_secs(10))?;
    conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON;")?;
    conn.execute_batch(SCHEMA)?;
    // Columns added after the first release; ALTER fails harmlessly when they already exist.
    for (table, col) in [("threads", "model TEXT"), ("threads", "effort TEXT"), ("threads", "commands TEXT"), ("threads", "active_model TEXT"), ("threads", "resume_at INTEGER"), ("threads", "resume_note TEXT"), ("jobs", "priority TEXT"), ("jobs", "priority_rank INTEGER"), ("pipelines", "model TEXT"), ("pipelines", "effort TEXT"), ("pipelines", "repo_ids TEXT"), ("pipelines", "review_first INTEGER NOT NULL DEFAULT 0"), ("pipelines", "check_ai TEXT"), ("pipelines", "codex_model TEXT"), ("threads", "codex_model TEXT"), ("pipelines", "fix_builds INTEGER NOT NULL DEFAULT 1"), ("pipelines", "review_status TEXT"), ("pipelines", "branch_template TEXT"), ("pipelines", "atl_write INTEGER NOT NULL DEFAULT 1"), ("review_comments", "severity TEXT"), ("pr_watch", "build_state TEXT"), ("pr_watch", "build_head TEXT"), ("pr_watch", "build_url TEXT"), ("pr_watch", "build_name TEXT"), ("pr_watch", "build_fixes INTEGER NOT NULL DEFAULT 0"), ("pr_watch", "ready_head TEXT"), ("pr_watch", "merged_at INTEGER"), ("repos", "jira_match TEXT"), ("work_items", "repos TEXT"), ("work_items", "ticket_dir TEXT"), ("jobs", "base_branch TEXT"), ("jobs", "note TEXT"), ("jobs", "start_now INTEGER NOT NULL DEFAULT 0"), ("git_accounts", "me TEXT"), ("work_items", "base_branch TEXT"), ("work_items", "held_for TEXT"), ("pr_watch", "title TEXT"), ("pr_watch", "author TEXT"), ("pr_watch", "branch TEXT"), ("pr_watch", "base TEXT"), ("pr_watch", "origin TEXT"), ("pr_watch", "updated TEXT")] {
        let _ = conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {col}"));
    }
    let _ = DATA_DIR.set(dir);
    let _ = DB.set(Mutex::new(conn));
    // New installs start with these on; earlier ones keep working as they did (Settings and first-time setup have them).
    // Moving between subscriptions is a choice: the providers' terms don't clearly allow it.
    if new { set_setting("clean_env", "1"); set_setting("chat_auto_fallback", "0"); }
    if !new && get_setting("setup_done", "").is_empty() && get("SELECT 1 AS x FROM pipelines", &[]).is_some() { set_setting("setup_done", "1"); }
    // Failed builds from before this version are only shown, not acted on.
    link_earlier_prs();
    finish_empty_jobs();
    // Accounts were once named "Claude (current login)". The part in brackets told nobody anything.
    for (table, col) in [("ai_accounts", "label"), ("skill_seen", "place"), ("skill_reviews", "account")] { run(&format!("UPDATE {table} SET {col} = replace({col}, ' (current login)', '') WHERE {col} LIKE '% (current login)'"), &[]); }
    if get_setting("builds_since", "").is_empty() { set_setting("builds_since", &crate::util::now().to_string()); }
    Ok(())
}

/// Every pull request a ticket has had: pr_watch keeps the current one per repository, the jobs name the earlier ones.
pub fn link_earlier_prs() {
    run("INSERT OR IGNORE INTO ticket_prs(repo_id, pr_id, pipeline_id, issue_key, pr_url, state) SELECT repo_id, pr_id, pipeline_id, issue_key, pr_url, state FROM pr_watch
         WHERE origin = 'agentdeck' AND repo_id IS NOT NULL AND pr_id IS NOT NULL AND pipeline_id IS NOT NULL AND issue_key IS NOT NULL", &[]);
    run("INSERT OR IGNORE INTO ticket_prs(repo_id, pr_id, pipeline_id, issue_key, pr_url) SELECT r.id, j.pr_id, j.pipeline_id, j.issue_key, j.pr_url FROM jobs j JOIN repos r ON instr(lower(j.pr_url), '/' || lower(r.slug) || '/') > 0
         WHERE j.pr_id IS NOT NULL AND j.pipeline_id IS NOT NULL AND j.issue_key IS NOT NULL ORDER BY j.created_at", &[]);
}

/// Jobs that failed only because there was nothing left to merge are finished.
fn finish_empty_jobs() {
    for j in all("SELECT id, status, error FROM jobs WHERE status IN ('failed', 'done') AND (error LIKE '%There are no changes to be pulled%' OR error LIKE '%No commits between%')", &[]) {
        let (id, status) = (crate::util::s(&j, "id"), crate::util::s(&j, "status"));
        match crate::util::real_failures(&crate::util::s(&j, "error")) {
            Some(e) => run("UPDATE jobs SET error = ?1 WHERE id = ?2", &[&e, &id]),
            None => run("UPDATE jobs SET status = 'done', error = ?1 WHERE id = ?2", &[&(status == "failed").then_some("Nothing new to merge"), &id]),
        };
    }
}

/// There is something in the database worth a backup.
pub fn had_data() -> bool { get("SELECT 1 AS x FROM pipelines UNION SELECT 1 FROM threads UNION SELECT 1 FROM ai_accounts LIMIT 1", &[]).is_some() }
/// A complete, compacted copy of the open database.
pub fn copy_to(path: &Path) -> anyhow::Result<()> { with(|c| c.execute("VACUUM INTO ?1", [path.to_string_lossy().to_string()]))?; Ok(()) }
/// Fails unless `path` is a healthy Otium Code database.
pub fn check_file(path: &Path) -> anyhow::Result<()> {
    let c = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let r: String = c.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
    if r != "ok" { anyhow::bail!("This backup is damaged: {r}"); }
    c.query_row("SELECT COUNT(*) FROM pipelines", [], |_| Ok(())).map_err(|_| anyhow::anyhow!("This isn't an Otium Code backup"))
}
/// Moves what is still in the write-ahead log into the database file, before that file is renamed.
pub fn fold_wal(path: &Path) -> anyhow::Result<()> {
    let c = Connection::open(path)?;
    let busy: i64 = c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
    if busy != 0 { anyhow::bail!("the database is in use"); }
    Ok(())
}

/// Whether the database is open (the activity log can be written before it is).
pub fn ready() -> bool { DB.get().is_some() }

fn with<T>(f: impl FnOnce(&Connection) -> T) -> T {
    let guard = DB.get().expect("db not initialised").lock().unwrap_or_else(|e| e.into_inner());
    f(&guard)
}

fn row_to_json(row: &rusqlite::Row, names: &[String]) -> Value {
    let mut m = Map::new();
    for (i, n) in names.iter().enumerate() {
        let v = match row.get_ref(i) {
            Ok(ValueRef::Null) | Err(_) => Value::Null,
            Ok(ValueRef::Integer(x)) => Value::from(x),
            Ok(ValueRef::Real(x)) => Value::from(x),
            Ok(ValueRef::Text(t)) => Value::from(String::from_utf8_lossy(t).to_string()),
            Ok(ValueRef::Blob(_)) => Value::Null,
        };
        m.insert(n.clone(), v);
    }
    Value::Object(m)
}

/// All rows as JSON objects keyed by column name.
pub fn all(sql: &str, params: &[&dyn ToSql]) -> Vec<Value> {
    with(|c| {
        let mut st = match c.prepare(sql) { Ok(s) => s, Err(e) => { eprintln!("SQL error {e}: {sql}"); return vec![]; } };
        let names: Vec<String> = st.column_names().iter().map(|s| s.to_string()).collect();
        let rows = st.query_map(params, |r| Ok(row_to_json(r, &names)));
        match rows { Ok(it) => it.filter_map(|r| r.ok()).collect(), Err(e) => { eprintln!("SQL error {e}: {sql}"); vec![] } }
    })
}

pub fn get(sql: &str, params: &[&dyn ToSql]) -> Option<Value> {
    all(sql, params).into_iter().next()
}

/// Execute a statement; returns (changed rows, last insert rowid).
pub fn run(sql: &str, params: &[&dyn ToSql]) -> (usize, i64) {
    with(|c| match c.execute(sql, params) {
        Ok(n) => (n, c.last_insert_rowid()),
        Err(e) => { eprintln!("SQL error {e}: {sql}"); (0, 0) }
    })
}

pub fn get_setting(key: &str, fallback: &str) -> String {
    get("SELECT value FROM settings WHERE key = ?1", &[&key])
        .and_then(|v| v["value"].as_str().map(String::from))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fallback.to_string())
}

pub fn set_setting(key: &str, value: &str) {
    run("INSERT INTO settings(key, value) VALUES(?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", &[&key, &value]);
}

/// Returns true if newly seen.
pub fn mark_seen(scope: &str, key: &str) -> bool {
    run("INSERT OR IGNORE INTO seen_items(scope, key, created_at) VALUES(?1, ?2, ?3)", &[&scope, &key, &crate::util::now()]).0 > 0
}
