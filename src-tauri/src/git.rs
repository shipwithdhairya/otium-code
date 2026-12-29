//! Git connectors: Bitbucket / GitHub / GitLab / generic https remotes.
//! Credentials reach git through GIT_ASKPASS = this executable (see `askpass_main`), never through remotes or config.
use crate::atlassian::HTTP;
use crate::bus;
use crate::db;
use crate::proc::{self, EnvEdits};
use crate::secrets::{dec, encrypt};
use crate::util::*;
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde_json::{json, Value};
use std::path::Path;

/// When git invokes us as GIT_ASKPASS, answer the prompt and exit (called first thing in main()).
pub fn askpass_main() -> bool {
    if std::env::var("AGENTDECK_ASKPASS").ok().as_deref() != Some("1") { return false; }
    let prompt = std::env::args().skip(1).collect::<Vec<_>>().join(" ").to_lowercase();
    // Only for the account's own server: a repo's address, or a redirect, must not collect the token.
    let expected = std::env::var("AGENTDECK_GIT_ORIGIN").unwrap_or_default();
    if expected.is_empty() || origin_of(prompt.split('\'').nth(1).unwrap_or("")).as_deref() != Some(expected.as_str()) { return true; }
    let v = if prompt.contains("username") { std::env::var("AGENTDECK_GIT_USER") } else { std::env::var("AGENTDECK_GIT_PASS") };
    use std::io::Write;
    let _ = std::io::stdout().write_all(v.unwrap_or_default().as_bytes());
    true
}

pub fn list_accounts() -> Vec<Value> { db::all("SELECT * FROM git_accounts ORDER BY created_at", &[]) }
pub fn get_account(id: &str) -> Option<Value> { db::get("SELECT * FROM git_accounts WHERE id = ?1", &[&id]) }
pub fn public(g: &Value) -> Value { let mut v = g.clone(); v.as_object_mut().unwrap().remove("secret"); v }
pub fn list_repos() -> Vec<Value> {
    db::all("SELECT * FROM repos ORDER BY created_at", &[]).into_iter().map(|mut r| {
        let cloned = Path::new(&s(&r, "local_path")).join(".git").exists();
        r["cloned"] = json!(cloned);
        r
    }).collect()
}
pub fn get_repo(id: &str) -> Option<Value> { db::get("SELECT * FROM repos WHERE id = ?1", &[&id]) }

/// "scheme://host[:port]" of a web address, lower case, without any user name.
fn origin_of(url: &str) -> Option<String> {
    let u = reqwest::Url::parse(url.trim()).ok().filter(|u| matches!(u.scheme(), "http" | "https"))?;
    Some(format!("{}://{}{}", u.scheme(), u.host_str()?, u.port().map(|p| format!(":{p}")).unwrap_or_default()))
}
/// The host of a git address: https://host/…, ssh://git@host/… or git@host:path.
fn host_of(url: &str) -> Option<String> {
    let url = url.trim();
    if url.starts_with("http://") { return None; } // tokens never go over an unencrypted connection by guesswork
    if url.contains("://") { return reqwest::Url::parse(url).ok()?.host_str().map(|h| h.to_lowercase()); }
    let (at, _) = url.split_once(':')?;
    let h = at.rsplit('@').next()?.to_lowercase();
    (h.contains('.') && !h.contains(['/', '\\'])).then_some(h)
}
/// The server an account signs in to (None: a generic account without an address).
fn account_url(g: &Value) -> Option<String> {
    os(g, "base_url").or_else(|| Some(match s(g, "provider").as_str() { "bitbucket" => "https://bitbucket.org", "github" => "https://github.com", "gitlab" => "https://gitlab.com", _ => return None }.to_string()))
}
/// The first account that signs in to the server `url` is on.
fn account_at(url: &str) -> Option<Value> {
    let host = host_of(url)?;
    list_accounts().into_iter().find(|g| account_url(g).and_then(|u| host_of(&u)).as_deref() == Some(host.as_str()))
}
/// A pull request number, as used in the providers' addresses.
fn pr_no(pr: &str) -> R<&str> {
    if pr.is_empty() || !pr.chars().all(|c| c.is_ascii_digit()) { anyhow::bail!("Not a pull request number: {}", truncate(pr, 40)); }
    Ok(pr)
}

fn default_git_user(p: &str) -> &'static str {
    match p { "bitbucket" => "x-bitbucket-api-token-auth", "github" => "x-access-token", "gitlab" => "oauth2", _ => "" }
}
fn changed() { bus::invalidate("accounts"); bus::invalidate("graph"); }

pub fn create_account(i: &Value) -> Value {
    let id = uid("git_");
    let provider = s(i, "provider");
    let git_user = os(i, "git_user").unwrap_or_else(|| default_git_user(&provider).to_string());
    db::run("INSERT INTO git_accounts(id, provider, label, base_url, api_user, git_user, secret, author_name, author_email, created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
        &[&id, &provider, &s(i, "label"), &os(i, "base_url").map(|u| u.trim_end_matches('/').to_string()), &os(i, "api_user"), &git_user,
          &encrypt(s(i, "token").trim()), &os(i, "author_name"), &os(i, "author_email"), &now()]);
    changed();
    public(&get_account(&id).unwrap())
}

pub fn update_account(id: &str, p: &Value) -> R<()> {
    let g = get_account(id).ok_or_else(|| anyhow::anyhow!("Git account not found"))?;
    let pick = |k: &str| if has(p, k) { os(p, k) } else { os(&g, k) };
    db::run("UPDATE git_accounts SET label=?1, base_url=?2, api_user=?3, git_user=?4, secret=?5, author_name=?6, author_email=?7, me=NULL WHERE id=?8",
        &[&os(p, "label").unwrap_or(s(&g, "label")), &pick("base_url"), &pick("api_user"), &os(p, "git_user").unwrap_or(s(&g, "git_user")),
          &os(p, "token").map(|t| encrypt(t.trim())).unwrap_or(s(&g, "secret")), &pick("author_name"), &pick("author_email"), &id]);
    changed();
    Ok(())
}
/// The account's own name, as its provider writes it on pull requests. Asked once per start, and until it is known.
pub async fn learn_me(repo: &Value) {
    static ASKED: once_cell::sync::Lazy<std::sync::Mutex<std::collections::HashSet<String>>> = once_cell::sync::Lazy::new(Default::default);
    let Some(g) = account_for(repo) else { return };
    let id = s(&g, "id");
    if os(&g, "me").is_some() && ASKED.lock().unwrap().contains(&id) { return; }
    let (url, field) = match s(&g, "provider").as_str() {
        "bitbucket" => (format!("{BB}/user"), "display_name"),
        "github" => (format!("{}/user", gh_api(&g)), "login"),
        "gitlab" => (format!("{}/user", gl_api(&g)), "name"),
        _ => return,
    };
    if let Some(me) = api(&g, "GET", &url, None).await.ok().and_then(|u| os(&u, field)) {
        // Only if the account wasn't given another token meanwhile.
        db::run("UPDATE git_accounts SET me = ?1 WHERE id = ?2 AND secret = ?3", &[&me, &id, &s(&g, "secret")]);
        ASKED.lock().unwrap().insert(id);
    }
}
pub fn delete_account(id: &str) { db::run("DELETE FROM git_accounts WHERE id = ?1", &[&id]); changed(); }

pub fn create_repo(i: &Value) -> Value {
    let id = uid("repo_");
    let slug = s(i, "slug").trim().trim_end_matches(".git").to_string();
    db::run("INSERT INTO repos(id, label, git_account_id, slug, clone_url, local_path, base_branch, created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
        &[&id, &os(i, "label").unwrap_or(slug.clone()), &os(i, "git_account_id"), &slug, &os(i, "clone_url"), &s(i, "local_path"),
          &os(i, "base_branch").unwrap_or("main".into()), &now()]);
    changed();
    get_repo(&id).unwrap()
}

pub fn update_repo(id: &str, p: &Value) -> R<()> {
    let r = get_repo(id).ok_or_else(|| anyhow::anyhow!("Repo not found"))?;
    let pick = |k: &str| if has(p, k) { os(p, k) } else { os(&r, k) };
    db::run("UPDATE repos SET label=?1, git_account_id=?2, slug=?3, clone_url=?4, local_path=?5, base_branch=?6 WHERE id=?7",
        &[&os(p, "label").unwrap_or(s(&r, "label")), &pick("git_account_id"), &os(p, "slug").unwrap_or(s(&r, "slug")), &pick("clone_url"),
          &os(p, "local_path").unwrap_or(s(&r, "local_path")), &os(p, "base_branch").unwrap_or(s(&r, "base_branch")), &id]);
    if p["cloud_ids"].is_array() { db::run("UPDATE repos SET cloud_ids = ?1 WHERE id = ?2", &[&p["cloud_ids"].to_string(), &id]); }
    if has(p, "jira_match") { db::run("UPDATE repos SET jira_match = ?1 WHERE id = ?2", &[&os(p, "jira_match"), &id]); }
    changed();
    Ok(())
}
/// The repo for a project directory: the existing one with that folder, or a new one read from the folder's git
/// remote and default branch, signed in with a git account for that host when you have one.
pub async fn repo_from_folder(path: &str) -> R<Value> {
    let path = path.trim().trim_end_matches(['\\', '/']).to_string();
    let dir = std::path::Path::new(&path);
    if !dir.is_dir() { anyhow::bail!("{path} isn't a folder"); }
    let norm = |p: &str| p.replace('/', "\\").trim_end_matches('\\').to_lowercase();
    if let Some(r) = list_repos().into_iter().find(|r| norm(&s(r, "local_path")) == norm(&path)) { return Ok(r); }
    let url = git(&["remote", "get-url", "origin"], dir, None).await.map(|x| x.trim().to_string())
        .map_err(|_| anyhow::anyhow!("{path} isn't a git checkout with an \"origin\" remote"))?;
    let base = git(&["symbolic-ref", "--short", "refs/remotes/origin/HEAD"], dir, None).await.ok()
        .map(|x| x.trim().trim_start_matches("origin/").to_string()).filter(|x| !x.is_empty()).unwrap_or_else(|| "main".into());
    // workspace/repo from https://host/workspace/repo(.git) or git@host:workspace/repo(.git)
    let tail = url.rsplit_once(':').filter(|_| !url.contains("://")).map(|x| x.1.to_string())
        .unwrap_or_else(|| url.splitn(4, '/').nth(3).unwrap_or("").to_string());
    let slug = tail.trim_end_matches(".git").trim_matches('/').to_string();
    let acct = account_at(&url).map(|g| s(&g, "id"));
    let label = slug.rsplit('/').next().unwrap_or(&slug).to_string();
    Ok(create_repo(&json!({ "label": label, "slug": slug, "clone_url": url, "local_path": path, "base_branch": base, "git_account_id": acct })))
}

pub fn delete_repo(id: &str) { db::run("DELETE FROM repos WHERE id = ?1", &[&id]); changed(); }

// ---------- git process ----------
/// The account for a git command that talks to `url` (or to the first web address in its arguments). Remotes over ssh sign in
/// with your ssh key, so git gets no token for them.
fn auth_env(g: Option<&Value>, url: Option<&str>) -> EnvEdits {
    let mut env: EnvEdits = vec![("GIT_TERMINAL_PROMPT".into(), Some("0".into()))];
    if let (Some(g), Some(remote)) = (g, url.and_then(origin_of)) {
        let exe = std::env::current_exe().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
        env.push(("GIT_ASKPASS".into(), Some(exe)));
        env.push(("AGENTDECK_ASKPASS".into(), Some("1".into())));
        env.push(("AGENTDECK_GIT_USER".into(), Some(s(g, "git_user"))));
        env.push(("AGENTDECK_GIT_PASS".into(), Some(dec(g, "secret"))));
        env.push(("AGENTDECK_GIT_ORIGIN".into(), Some(account_url(g).and_then(|u| origin_of(&u)).unwrap_or(remote))));
    }
    env
}

/// Options for git commands that sign in: no configured credential helpers (e.g. Git Credential Manager), so the chosen
/// account is the one used, and no hooks, because a repo's scripts would find the token in their environment.
fn signed_in(g: Option<&Value>) -> Vec<String> {
    if g.is_none() { return vec![]; }
    let none = db::data_dir().join("no-hooks");
    let _ = std::fs::create_dir_all(&none);
    vec!["-c".into(), "core.fsmonitor=false".into(), "-c".into(), "credential.helper=".into(), "-c".into(), format!("core.hooksPath={}", none.to_string_lossy().replace('\\', "/"))]
}

pub async fn git(args: &[&str], cwd: &Path, g: Option<&Value>) -> R<String> {
    let mut full = signed_in(g);
    full.extend(args.iter().map(|x| x.to_string()));
    let env = auth_env(g, args.iter().copied().find(|a| origin_of(a).is_some()));
    let mut r = proc::capture("git", &full, &env, Some(cwd), None, 600).await;
    // Tickets worked on at the same time share a clone: git refuses while another one is just updating it.
    let mut tries = 0;
    while r.code != 0 && tries < 8 && ["fetch", "worktree"].contains(args.first().unwrap_or(&"")) && ["cannot lock ref", "could not lock", "Unable to create", "File exists"].iter().any(|m| r.err.contains(m)) {
        tries += 1;
        tokio::time::sleep(std::time::Duration::from_millis(250 * tries)).await;
        r = proc::capture("git", &full, &env, Some(cwd), None, 600).await;
    }
    if r.code != 0 { anyhow::bail!("git {} failed: {}", args.first().unwrap_or(&""), truncate(r.err.trim(), 1500)); }
    Ok(r.out.trim().to_string())
}

/// Branches a ticket's branch can start from: the checkout's remote-tracking branches (as of its last fetch) and local ones.
pub async fn branches(repo: &Value) -> R<Vec<String>> {
    let local = Path::new(&s(repo, "local_path")).to_path_buf();
    if !local.join(".git").exists() { return Ok(vec![s(repo, "base_branch")]); }
    let out = git(&["for-each-ref", "--format=%(refname)", "refs/remotes/origin", "refs/heads"], &local, None).await?;
    let mut list: Vec<String> = out.lines().filter_map(|l| l.strip_prefix("refs/remotes/origin/").or_else(|| l.strip_prefix("refs/heads/")))
        .filter(|b| *b != "HEAD" && !b.starts_with("agentdeck/")).map(String::from).collect();
    let base = s(repo, "base_branch");
    if !list.contains(&base) { list.push(base.clone()); }
    list.sort(); list.dedup();
    // The repo's base branch first.
    list.retain(|b| b != &base); list.insert(0, base);
    Ok(list)
}

pub fn remote_url(repo: &Value, g: Option<&Value>) -> R<String> {
    if let Some(u) = os(repo, "clone_url") { return Ok(u); }
    let p = g.map(|g| s(g, "provider")).unwrap_or("generic".into());
    let host = match g.and_then(|g| os(g, "base_url")) {
        Some(b) => b.trim_end_matches('/').to_string(),
        None => match p.as_str() { "bitbucket" => "https://bitbucket.org".into(), "github" => "https://github.com".into(), "gitlab" => "https://gitlab.com".into(), _ => anyhow::bail!("Generic repos need a clone URL") },
    };
    Ok(format!("{host}/{}.git", s(repo, "slug")))
}

pub async fn clone_repo(id: &str) -> R<String> {
    let repo = get_repo(id).ok_or_else(|| anyhow::anyhow!("Repo not found"))?;
    let g = os(&repo, "git_account_id").and_then(|x| get_account(&x));
    let local = s(&repo, "local_path");
    if Path::new(&local).join(".git").exists() { return Ok("Already cloned".into()); }
    let parent = Path::new(&local).parent().ok_or_else(|| anyhow::anyhow!("Bad local path"))?.to_path_buf();
    std::fs::create_dir_all(&parent)?;
    git(&["clone", &remote_url(&repo, g.as_ref())?, &local], &parent, g.as_ref()).await?;
    changed();
    Ok("Cloned".into())
}

/// Ensure a dedicated worktree for `branch` exists (from the remote base, or the remote branch if it exists).
pub async fn ensure_worktree(repo: &Value, branch: &str, wt: &Path, reuse_remote: bool) -> R<()> {
    let g = account_for(repo);
    let local = Path::new(&s(repo, "local_path")).to_path_buf();
    if !local.join(".git").exists() { anyhow::bail!("Repo {}: {} is not a git clone (use \"Clone\" on the repo first)", s(repo, "label"), local.display()); }
    let url = remote_url(repo, g.as_ref())?;
    let base = s(repo, "base_branch");
    git(&["fetch", &url, &format!("+refs/heads/{base}:refs/remotes/agentdeck/{base}")], &local, g.as_ref()).await?;
    let fetch_branch = |_: ()| format!("+refs/heads/{branch}:refs/remotes/agentdeck/{branch}");
    if wt.exists() {
        if reuse_remote && git(&["fetch", &url, &fetch_branch(())], &local, g.as_ref()).await.is_ok() {
            let _ = git(&["merge", "--ff-only", &format!("refs/remotes/agentdeck/{branch}")], wt, None).await;
        }
        return Ok(());
    }
    let _ = git(&["worktree", "prune"], &local, None).await;
    let mut start = format!("refs/remotes/agentdeck/{base}");
    if reuse_remote && git(&["fetch", &url, &fetch_branch(())], &local, g.as_ref()).await.is_ok() {
        start = format!("refs/remotes/agentdeck/{branch}");
    }
    if let Some(p) = wt.parent() { std::fs::create_dir_all(p)?; }
    git(&["worktree", "add", "-B", branch, &wt.to_string_lossy(), &start], &local, None).await?;
    Ok(())
}

/// Put an existing worktree on `branch` (as on the remote) when it is on another one, e.g. after the ticket's pull request
/// turned out to come from a different branch. Refuses while the worktree has uncommitted work or a merge in progress.
pub async fn follow_branch(repo: &Value, wt: &Path, branch: &str) -> R<bool> {
    let current = git(&["rev-parse", "--abbrev-ref", "HEAD"], wt, None).await?;
    // A branch can be checked out in only one worktree. When another (e.g. one of yours) has it, this worktree uses a local
    // alias of it instead; pushes always go to HEAD:refs/heads/<branch>, so they still land on the pull request.
    let alias = format!("agentdeck/pr/{branch}");
    if current.trim() == branch || current.trim() == alias { return Ok(false); }
    if merging(wt).await || !git(&["status", "--porcelain"], wt, None).await?.trim().is_empty() {
        anyhow::bail!("{} has uncommitted work on {}, so it can't move to the pull request's branch {branch}. Commit or discard it first.", wt.display(), current.trim());
    }
    let g = account_for(repo);
    let local = Path::new(&s(repo, "local_path")).to_path_buf();
    git(&["fetch", &remote_url(repo, g.as_ref())?, &format!("+refs/heads/{branch}:refs/remotes/agentdeck/{branch}")], &local, g.as_ref()).await?;
    let remote = format!("refs/remotes/agentdeck/{branch}");
    if let Err(e) = git(&["checkout", "-B", branch, &remote], wt, None).await {
        let m = e.to_string();
        if !(m.contains("already used by worktree") || m.contains("already checked out")) { return Err(e); }
        git(&["checkout", "-B", &alias, &remote], wt, None).await?;
    }
    Ok(true)
}

/// Commit everything outstanding; true if the branch has commits not on the base.
pub async fn commit_all(repo: &Value, wt: &Path, message: &str) -> R<bool> {
    let g = account_for(repo);
    git(&["add", "-A"], wt, None).await?;
    if merging(wt).await || !git(&["diff", "--cached", "--name-only"], wt, None).await?.is_empty() {
        let mut args: Vec<String> = vec![];
        if let Some(n) = g.as_ref().and_then(|g| os(g, "author_name")) { args.extend(["-c".into(), format!("user.name={n}")]); }
        if let Some(e) = g.as_ref().and_then(|g| os(g, "author_email")) { args.extend(["-c".into(), format!("user.email={e}")]); }
        args.extend(["commit".into(), "-m".into(), message.into()]);
        let refs: Vec<&str> = args.iter().map(|x| x.as_str()).collect();
        git(&refs, wt, None).await?;
    }
    let ahead = git(&["rev-list", "--count", &format!("refs/remotes/agentdeck/{}..HEAD", s(repo, "base_branch"))], wt, None).await?;
    Ok(ahead.parse::<i64>().unwrap_or(0) > 0)
}

/// Whether merging the worktree's branch would change its base branch, as the base is on the remote now. False once the
/// branch's work is all merged, also when it was squashed or rebased: there is nothing left to open a pull request for.
pub async fn adds_to_base(repo: &Value, wt: &Path) -> R<bool> {
    let g = account_for(repo);
    let base = s(repo, "base_branch");
    let at = format!("refs/remotes/agentdeck/{base}");
    git(&["fetch", &remote_url(repo, g.as_ref())?, &format!("+refs/heads/{base}:{at}")], wt, g.as_ref()).await?;
    if git(&["rev-list", "--count", &format!("{at}..HEAD")], wt, None).await? == "0" { return Ok(false); }
    let now = git(&["rev-parse", &format!("{at}^{{tree}}")], wt, None).await?;
    // Fails when merging would conflict: then there certainly is something to merge.
    Ok(match git(&["merge-tree", "--write-tree", &at, "HEAD"], wt, None).await { Ok(merged) => merged.lines().next() != Some(now.as_str()), Err(_) => true })
}

/// Merge the latest `from` branch (fetched from the remote) into the worktree's branch. Ok(empty) when it merged cleanly
/// or there was nothing to merge; Ok(files) when it stopped with conflicts (the merge is left in progress to resolve).
pub async fn merge_from(repo: &Value, wt: &Path, from: &str) -> R<Vec<String>> {
    let g = account_for(repo);
    let local = Path::new(&s(repo, "local_path")).to_path_buf();
    git(&["fetch", &remote_url(repo, g.as_ref())?, &format!("+refs/heads/{from}:refs/remotes/agentdeck/{from}")], &local, g.as_ref()).await?;
    let mut args: Vec<String> = vec![];
    if let Some(n) = g.as_ref().and_then(|g| os(g, "author_name")) { args.extend(["-c".into(), format!("user.name={n}")]); }
    if let Some(e) = g.as_ref().and_then(|g| os(g, "author_email")) { args.extend(["-c".into(), format!("user.email={e}")]); }
    args.extend(["merge".into(), "--no-edit".into(), format!("refs/remotes/agentdeck/{from}")]);
    let refs: Vec<&str> = args.iter().map(|x| x.as_str()).collect();
    match git(&refs, wt, None).await {
        Ok(_) => Ok(vec![]),
        Err(e) => {
            let files = conflicts(wt).await;
            if files.is_empty() { let _ = git(&["merge", "--abort"], wt, None).await; Err(e) } else { Ok(files) }
        }
    }
}

/// Files still unresolved in a worktree: unmerged in the index, or still holding conflict markers.
pub async fn conflicts(wt: &Path) -> Vec<String> {
    let mut out: Vec<String> = git(&["diff", "--name-only", "--diff-filter=U"], wt, None).await.unwrap_or_default().lines().map(String::from).filter(|l| !l.is_empty()).collect();
    if merging(wt).await {
        for l in git(&["grep", "-l", "-E", "^(<<<<<<< |>>>>>>> )"], wt, None).await.unwrap_or_default().lines() {
            if !l.is_empty() && !out.iter().any(|x| x == l) { out.push(l.to_string()); }
        }
    }
    out
}
pub async fn merging(wt: &Path) -> bool { git(&["rev-parse", "-q", "--verify", "MERGE_HEAD"], wt, None).await.is_ok() }
pub async fn abort_merge(wt: &Path) { let _ = git(&["merge", "--abort"], wt, None).await; }

/// How long a push may take. Repos can run their own checks first (a pre-push hook with the whole test suite).
pub const PUSH_LIMIT: std::time::Duration = std::time::Duration::from_secs(45 * 60);

/// The commit the remote's branch is at (None: no such branch).
async fn remote_head(url: &str, wt: &Path, branch: &str, g: Option<&Value>) -> R<Option<String>> {
    let ask = async { git(&["ls-remote", url, &format!("refs/heads/{branch}")], wt, g).await };
    let out = tokio::time::timeout(std::time::Duration::from_secs(90), ask).await.map_err(|_| anyhow::anyhow!("no answer"))??;
    Ok(out.split_whitespace().next().map(String::from))
}

/// Whether the remote's branch already is at the worktree's commit (false when it can't be asked).
pub async fn is_pushed(repo: &Value, wt: &Path, branch: &str) -> bool {
    let g = account_for(repo);
    let Ok(url) = remote_url(repo, g.as_ref()) else { return false };
    let Ok(head) = git(&["rev-parse", "HEAD"], wt, None).await else { return false };
    remote_head(&url, wt, branch, g.as_ref()).await.ok().flatten() == Some(head)
}

/// The npm script a push hook got to, from the header npm prints for each ("> name@version script").
fn hook_step(out: &str) -> Option<String> {
    out.lines().rev().find_map(|l| {
        let mut w = l.trim().strip_prefix("> ")?.split(' ');
        match (w.next(), w.next(), w.next()) { (Some(p), Some(script), None) if p.contains('@') => Some(script.to_string()), _ => None }
    })
}

/// Push the worktree's commit, unless the remote has it already. `progress` hears about the repo's own checks while they
/// run. A push that fails or runs out of time still counts if the commit did arrive.
pub async fn push_branch(repo: &Value, wt: &Path, branch: &str, progress: impl FnMut(&str)) -> R<()> {
    push_within(repo, wt, branch, PUSH_LIMIT, progress).await
}
/// Like `push_branch`, but only if the worktree is at `commit` (what the user approved).
pub async fn push_commit(repo: &Value, wt: &Path, branch: &str, commit: &str, progress: impl FnMut(&str)) -> R<()> {
    push_tries(repo, wt, branch, commit, PUSH_LIMIT, progress).await
}
pub async fn push_within(repo: &Value, wt: &Path, branch: &str, limit: std::time::Duration, progress: impl FnMut(&str)) -> R<()> {
    let head = git(&["rev-parse", "HEAD"], wt, None).await?;
    push_tries(repo, wt, branch, &head, limit, progress).await
}
/// Every try pushes the same commit: a try can come hours after the one before it, and what was committed meanwhile is
/// neither checked nor approved.
async fn push_tries(repo: &Value, wt: &Path, branch: &str, head: &str, limit: std::time::Duration, mut progress: impl FnMut(&str)) -> R<()> {
    let mut tries = 0;
    loop {
        let asleep = crate::awake::asleep();
        let r = push_once(repo, wt, branch, head, limit, &mut progress).await;
        tries += 1;
        // Cut off by the PC going to sleep: again, once it is back online.
        if r.is_ok() || tries == 3 || !crate::awake::cut_short(asleep) { return r; }
        bus::log("info", format!("{}: pushing again after the PC was asleep", s(repo, "label")));
        crate::awake::online(std::time::Duration::from_secs(600), || false).await;
    }
}
async fn push_once(repo: &Value, wt: &Path, branch: &str, head: &str, limit: std::time::Duration, progress: &mut impl FnMut(&str)) -> R<()> {
    let g = account_for(repo);
    let url = remote_url(repo, g.as_ref())?;
    // The checks run on the files as they are now, so these must be that commit's.
    if git(&["rev-parse", "HEAD"], wt, None).await? != head { anyhow::bail!("{} got new commits before it was pushed, so nothing was pushed", s(repo, "label")); }
    let before = remote_head(&url, wt, branch, g.as_ref()).await.unwrap_or(None);
    if before.as_deref() == Some(head) { return Ok(()); }
    let label = s(repo, "label");
    let hook = match git(&["rev-parse", "--git-path", "hooks/pre-push"], wt, None).await { Ok(p) => wt.join(p.trim()).is_file(), Err(_) => false };
    let t0 = crate::awake::clock();
    let elapsed = || crate::awake::clock().saturating_sub(t0);
    let mut tell = |_: std::time::Duration, out: &str| {
        let t = elapsed();
        if t.as_secs() < 10 { return; }
        let mins = if t.as_secs() < 60 { String::new() } else { format!(", {} min so far", t.as_secs() / 60) };
        progress(&if hook { format!("Running {label}'s own checks before pushing{}{mins}", hook_step(out).map(|x| format!(" ({x})")).unwrap_or_default()) }
            else { format!("Pushing {label}{mins}") });
    };
    let (mut code, mut out) = (Some(0), String::new());
    if hook {
        // The repo's checks run first and on their own, without the account: git would hand the hook the token too.
        let refs = db::data_dir().join("locks").join(format!("{}.refs", uid("push-")));
        std::fs::create_dir_all(refs.parent().unwrap())?;
        std::fs::write(&refs, format!("HEAD {head} refs/heads/{branch} {}\n", before.clone().unwrap_or("0".repeat(head.len()))))?;
        let args: Vec<String> = ["hook", "run", &format!("--to-stdin={}", refs.to_string_lossy()), "pre-push", "--", &url, &url].iter().map(|x| x.to_string()).collect();
        let _refs = Temp(refs);
        (code, out) = proc::watch("git", &args, &auth_env(None, None), wt, limit, None, &mut tell).await;
        if code == Some(129) { anyhow::bail!("{label} runs checks before a push, which needs Git 2.40 or newer. Update Git for Windows and try again; nothing was pushed."); }
    }
    if code == Some(0) {
        let mut args = signed_in(g.as_ref());
        args.extend(["push".into(), "--no-verify".into(), url.clone(), format!("{head}:refs/heads/{branch}")]); // the commit that was checked, even if there is a newer one by now
        (code, out) = proc::watch("git", &args, &auth_env(g.as_ref(), Some(&url)), wt, limit.saturating_sub(elapsed()).max(std::time::Duration::from_secs(300).min(limit)), Some(std::time::Duration::from_secs(180)), &mut tell).await;
    }
    if code == Some(0) { crate::audit::add("App", "Pushed", &format!("{label} · {branch}"), &truncate(head, 12)); return Ok(()); }
    let there = remote_head(&url, wt, branch, g.as_ref()).await.map(|h| h.as_deref() == Some(head));
    if matches!(there, Ok(true)) { bus::log("warn", format!("{label}: git push reported a problem, but {branch} did arrive")); return Ok(()); }
    let step = hook_step(&out);
    let ran = step.as_ref().map(|x| format!(" (npm run {x})")).unwrap_or_default();
    let after = if there.is_ok() { "the branch was not pushed" } else { "it couldn't be confirmed whether the branch was pushed" };
    if code.is_none() {
        let mins = limit.as_secs() / 60;
        if hook { anyhow::bail!("the repo's own checks before pushing{ran} were still running after {mins} minutes, so they were stopped; {after}"); }
        anyhow::bail!("git push was still running after {mins} minutes, so it was stopped; {after}");
    }
    if hook && step.is_some() && !out.contains("[rejected]") && !out.contains("[remote rejected]") {
        anyhow::bail!("the repo's own checks before pushing failed{ran}; {after}:\n{}", tail(out.trim(), 1500));
    }
    anyhow::bail!("git push failed: {}", tail(out.trim(), 1500))
}

/// A file removed again when this is dropped.
pub struct Temp(pub std::path::PathBuf);
impl Drop for Temp { fn drop(&mut self) { let _ = std::fs::remove_file(&self.0); } }

/// Held while a ticket is pushed, so its pushes go one at a time. A file lock, because the agent's push_ticket runs in a
/// process of its own; Windows releases it if that process ends.
pub struct PushLock(#[allow(dead_code)] std::fs::File);
pub async fn push_lock(ticket: &str, mut waiting: impl FnMut()) -> R<PushLock> {
    let dir = db::data_dir().join("locks");
    std::fs::create_dir_all(&dir)?;
    let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join(format!("push-{}.lock", slugify(ticket, 80))))?;
    let t0 = crate::awake::clock();
    let mut told = false;
    loop {
        match f.try_lock() {
            Ok(()) => return Ok(PushLock(f)),
            Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
            Err(std::fs::TryLockError::WouldBlock) => {}
        }
        if !told { told = true; waiting(); }
        if crate::awake::clock().saturating_sub(t0) > PUSH_LIMIT * 2 { anyhow::bail!("Another push of this ticket is still running. Try again when it has finished."); }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
}

// ---------- provider REST APIs ----------
const BB: &str = "https://api.bitbucket.org/2.0";
fn gh_api(g: &Value) -> String { os(g, "base_url").map(|b| format!("{b}/api/v3")).unwrap_or("https://api.github.com".into()) }
fn gl_api(g: &Value) -> String { format!("{}/api/v4", os(g, "base_url").unwrap_or("https://gitlab.com".into())) }

/// Debug builds only: tests and the demo use a stand-in for Bitbucket on this PC (scripts/demo/server.py).
fn at(url: &str) -> String {
    #[cfg(debug_assertions)]
    if let (Ok(to), Some(rest)) = (std::env::var("AGENTDECK_BITBUCKET_API"), url.strip_prefix(BB)) { if to.starts_with("http://127.0.0.1:") { return format!("{to}{rest}"); } }
    url.to_string()
}

async fn api(g: &Value, method: &str, url: &str, body: Option<Value>) -> R<Value> {
    let token = dec(g, "secret");
    let mut r = HTTP.request(method.parse()?, at(url)).header("Accept", "application/json");
    r = match s(g, "provider").as_str() {
        "bitbucket" => r.header("Authorization", format!("Basic {}", B64.encode(format!("{}:{}", os(g, "api_user").unwrap_or(s(g, "git_user")), token)))),
        "github" => r.header("Authorization", format!("Bearer {token}")).header("Accept", "application/vnd.github+json"),
        "gitlab" => r.header("PRIVATE-TOKEN", token),
        _ => r,
    };
    if let Some(b) = body { r = r.json(&b); }
    let res = r.send().await?;
    let st = res.status();
    let text = res.text().await.unwrap_or_default();
    if !st.is_success() { anyhow::bail!("{} API {}: {}", s(g, "provider"), st, truncate(&text, 500)); }
    Ok(if text.is_empty() { Value::Null } else { serde_json::from_str(&text).unwrap_or(Value::Null) })
}

/// Plain text, e.g. a build's log.
async fn api_text(g: &Value, url: &str) -> R<String> {
    let token = dec(g, "secret");
    let r = HTTP.get(at(url));
    let r = match s(g, "provider").as_str() {
        "bitbucket" => r.header("Authorization", format!("Basic {}", B64.encode(format!("{}:{}", os(g, "api_user").unwrap_or(s(g, "git_user")), token)))),
        "github" => r.header("Authorization", format!("Bearer {token}")).header("Accept", "application/vnd.github+json"),
        _ => r.header("PRIVATE-TOKEN", token),
    };
    let res = r.send().await?;
    if !res.status().is_success() { anyhow::bail!("{} API {}", s(g, "provider"), res.status()); }
    Ok(String::from_utf8_lossy(&res.bytes().await?).to_string())
}

/// One word for several builds: failed when one did, else running while one is, else passed (none: there are no builds).
fn build_state(all: &[&str]) -> &'static str {
    if all.contains(&"failed") { "failed" } else if all.contains(&"running") { "running" } else if all.contains(&"passed") { "passed" } else { "none" }
}
fn bb_state(x: &str) -> &'static str { match x { "SUCCESSFUL" => "passed", "INPROGRESS" => "running", "FAILED" => "failed", _ => "stopped" } }
fn gh_state(status: &str, conclusion: &str) -> &'static str {
    match (status, conclusion) { ("completed", "failure" | "timed_out" | "startup_failure") => "failed", ("completed", "success" | "neutral" | "skipped") => "passed", ("completed", _) => "stopped", _ => "running" }
}
fn gl_state(x: &str) -> &'static str { match x { "success" => "passed", "failed" => "failed", "canceled" | "skipped" | "manual" => "stopped", _ => "running" } }

/// The builds of a PR's latest commit: { state: none | running | passed | failed, head, url, updated, failed: [{ name, url, id }] }.
pub async fn pr_builds(repo: &Value, pr: &str) -> R<Value> {
    let pr = pr_no(pr)?;
    let g = account_for(repo).ok_or_else(|| anyhow::anyhow!("No git account"))?;
    let slug = s(repo, "slug");
    let arr = |v: &Value| v.as_array().cloned().unwrap_or_default();
    // (state, name, url, id, updated)
    let (head, builds): (String, Vec<(&'static str, String, Option<String>, String, Option<String>)>) = match s(&g, "provider").as_str() {
        "bitbucket" => {
            let p = api(&g, "GET", &format!("{BB}/repositories/{slug}/pullrequests/{pr}"), None).await?;
            let head = s(&p["source"]["commit"], "hash");
            let r = api(&g, "GET", &format!("{BB}/repositories/{slug}/pullrequests/{pr}/statuses?pagelen=100"), None).await?;
            // A PR's list can hold builds of earlier commits: keep the latest commit's.
            let of_head = |x: &Value| os(&x["commit"], "hash").or_else(|| x["links"]["commit"]["href"].as_str().and_then(|h| h.rsplit('/').next().map(String::from))).map_or(true, |h| h.starts_with(&head) || head.starts_with(&h));
            (head.clone(), arr(&r["values"]).iter().filter(|x| of_head(x)).map(|x| (bb_state(&s(x, "state")), os(x, "name").unwrap_or(s(x, "key")), os(x, "url"), s(x, "key"), os(x, "updated_on"))).collect())
        }
        "github" => {
            let p = api(&g, "GET", &format!("{}/repos/{slug}/pulls/{pr}", gh_api(&g)), None).await?;
            let head = s(&p["head"], "sha");
            let r = api(&g, "GET", &format!("{}/repos/{slug}/commits/{head}/check-runs?per_page=100", gh_api(&g)), None).await?;
            let mut v: Vec<_> = arr(&r["check_runs"]).iter().map(|x| (gh_state(&s(x, "status"), &s(x, "conclusion")), s(x, "name"), os(x, "html_url"), s(x, "id"), os(x, "completed_at"))).collect();
            // Services that report the older way.
            if let Ok(r) = api(&g, "GET", &format!("{}/repos/{slug}/commits/{head}/status", gh_api(&g)), None).await {
                v.extend(arr(&r["statuses"]).iter().map(|x| (match s(x, "state").as_str() { "success" => "passed", "pending" => "running", _ => "failed" }, s(x, "context"), os(x, "target_url"), String::new(), os(x, "updated_at"))));
            }
            (head, v)
        }
        "gitlab" => {
            let proj = urlencoding::encode(&slug).to_string();
            let p = api(&g, "GET", &format!("{}/projects/{proj}/merge_requests/{pr}", gl_api(&g)), None).await?;
            let h = &p["head_pipeline"];
            let mut v = vec![];
            if h.is_object() {
                let st = gl_state(&s(h, "status"));
                if st == "failed" {
                    let jobs = api(&g, "GET", &format!("{}/projects/{proj}/pipelines/{}/jobs?scope[]=failed&per_page=50", gl_api(&g), s(h, "id")), None).await?;
                    v.extend(arr(&jobs).iter().filter(|j| !b(j, "allow_failure")).map(|j| ("failed", s(j, "name"), os(j, "web_url"), s(j, "id"), os(j, "finished_at"))));
                }
                if v.is_empty() { v.push((st, "Pipeline".into(), os(h, "web_url"), String::new(), os(h, "updated_at"))); }
            }
            (s(&p, "sha"), v)
        }
        _ => anyhow::bail!("This git provider has no build API"),
    };
    let states: Vec<&str> = builds.iter().map(|x| x.0).collect();
    Ok(json!({ "state": build_state(&states), "head": head, "url": builds.first().and_then(|x| x.2.clone()), "updated": builds.iter().filter_map(|x| x.4.clone()).max(),
        "failed": builds.iter().filter(|x| x.0 == "failed").map(|x| json!({ "name": x.1, "url": x.2, "id": x.3 })).collect::<Vec<_>>() }))
}

/// The log of a failed build from `pr_builds` (Bitbucket: its failed steps; needs the read:pipeline scope).
pub async fn build_log(repo: &Value, head: &str, build: &Value) -> R<String> {
    let g = account_for(repo).ok_or_else(|| anyhow::anyhow!("No git account"))?;
    let slug = s(repo, "slug");
    let id = s(build, "id");
    match s(&g, "provider").as_str() {
        "bitbucket" => {
            let base = format!("{BB}/repositories/{slug}/pipelines");
            let r = api(&g, "GET", &format!("{base}/?sort=-created_on&pagelen=50"), None).await?;
            let run = r["values"].as_array().cloned().unwrap_or_default().into_iter()
                .find(|p| s(&p["target"]["commit"], "hash").starts_with(head) && !head.is_empty() && matches!(s(&p["state"]["result"], "name").as_str(), "FAILED" | "ERROR"))
                .ok_or_else(|| anyhow::anyhow!("the build wasn't made by Bitbucket Pipelines"))?;
            let run = urlencoding::encode(&s(&run, "uuid")).to_string();
            let steps = api(&g, "GET", &format!("{base}/{run}/steps/?pagelen=100"), None).await?;
            let mut out = String::new();
            for st in steps["values"].as_array().cloned().unwrap_or_default().iter().filter(|x| matches!(s(&x["state"]["result"], "name").as_str(), "FAILED" | "ERROR")).take(3) {
                let log = api_text(&g, &format!("{base}/{run}/steps/{}/log", urlencoding::encode(&s(st, "uuid")))).await?;
                out += &format!("--- step {} ---\n{}\n", s(st, "name"), tail(&log, 8000));
            }
            Ok(out)
        }
        "github" if !id.is_empty() => api_text(&g, &format!("{}/repos/{slug}/actions/jobs/{id}/logs", gh_api(&g))).await,
        "gitlab" if !id.is_empty() => api_text(&g, &format!("{}/projects/{}/jobs/{id}/trace", gl_api(&g), urlencoding::encode(&slug))).await,
        _ => anyhow::bail!("this build has no log here; open its page"),
    }
}

pub async fn test_account(id: &str) -> R<String> {
    let g = get_account(id).ok_or_else(|| anyhow::anyhow!("Git account not found"))?;
    Ok(match s(&g, "provider").as_str() {
        "bitbucket" => {
            // Sign-in, then each permission Otium Code needs, on a Bitbucket repo you added (read:repository, read:pullrequest).
            // Writing to pull requests can't be checked without opening one; it's needed to open PRs.
            let u = api(&g, "GET", &format!("{BB}/user"), None).await.map_err(|e| anyhow::anyhow!("Sign-in failed (check the Atlassian email and token, and the read:user:bitbucket scope): {e}"))?;
            let mut out = format!("Bitbucket: {} — read:user ✓", s(&u, "display_name"));
            if let Some(r) = list_repos().into_iter().find(|r| account_for(r).is_some_and(|a| s(&a, "id") == id)) {
                let slug = s(&r, "slug");
                let repo = api(&g, "GET", &format!("{BB}/repositories/{slug}"), None).await;
                let prs = api(&g, "GET", &format!("{BB}/repositories/{slug}/pullrequests?state=OPEN&pagelen=50"), None).await;
                out += &format!(" · read:repository {} · read:pullrequest {}", if repo.is_ok() { "✓" } else { "✗" },
                    match &prs { Ok(v) => format!("✓ ({} open PR{} in {slug})", v["values"].as_array().map(|a| a.len()).unwrap_or(0), if v["values"].as_array().map(|a| a.len()).unwrap_or(0) == 1 { "" } else { "s" }), Err(_) => "✗".into() });
                if repo.is_err() || prs.is_err() { anyhow::bail!("{out}. Missing scopes: the token needs read:repository:bitbucket and read:pullrequest:bitbucket (plus write:pullrequest:bitbucket to open PRs)."); }
                out += if api(&g, "GET", &format!("{BB}/repositories/{slug}/pipelines/?pagelen=1"), None).await.is_ok() { " · read:pipeline ✓" } else { " · read:pipeline ✗ (optional: lets the agent read the log of a failed build)" };
                out += " · write:pullrequest is checked when the first PR is opened";
            }
            out
        }
        "github" => { let u = api(&g, "GET", &format!("{}/user", gh_api(&g)), None).await?; format!("GitHub: {}", s(&u, "login")) }
        "gitlab" => { let u = api(&g, "GET", &format!("{}/user", gl_api(&g)), None).await?; format!("GitLab: {}", s(&u, "username")) }
        _ => "Generic git accounts are tested on first push".into(),
    })
}

pub async fn list_remote_repos(id: &str) -> R<Value> {
    let g = get_account(id).ok_or_else(|| anyhow::anyhow!("Git account not found"))?;
    let out: Vec<Value> = match s(&g, "provider").as_str() {
        "bitbucket" => api(&g, "GET", &format!("{BB}/repositories?role=member&pagelen=100&sort=-updated_on"), None).await?["values"].as_array().cloned().unwrap_or_default()
            .into_iter().map(|x| json!({ "slug": x["full_name"], "name": x["name"], "mainbranch": x["mainbranch"]["name"] })).collect(),
        "github" => api(&g, "GET", &format!("{}/user/repos?per_page=100&sort=updated", gh_api(&g)), None).await?.as_array().cloned().unwrap_or_default()
            .into_iter().map(|x| json!({ "slug": x["full_name"], "name": x["name"], "mainbranch": x["default_branch"] })).collect(),
        "gitlab" => api(&g, "GET", &format!("{}/projects?membership=true&per_page=100&order_by=last_activity_at", gl_api(&g)), None).await?.as_array().cloned().unwrap_or_default()
            .into_iter().map(|x| json!({ "slug": x["path_with_namespace"], "name": x["name"], "mainbranch": x["default_branch"] })).collect(),
        _ => vec![],
    };
    Ok(Value::Array(out))
}

/// Open (or find the existing) pull request. Returns (id, url).
pub async fn open_pull_request(repo: &Value, branch: &str, title: &str, body: &str) -> R<(String, String)> {
    let r = open_or_find(repo, branch, title, &crate::md::portable(body)).await?;
    crate::audit::add("App", "Opened a pull request", &format!("{} · {branch}", s(repo, "label")), &r.1);
    Ok(r)
}
async fn open_or_find(repo: &Value, branch: &str, title: &str, body: &str) -> R<(String, String)> {
    let g = account_for(repo).filter(|g| s(g, "provider") != "generic")
        .ok_or_else(|| anyhow::anyhow!("PR creation needs a Bitbucket, GitHub or GitLab account on the repo"))?;
    let slug = s(repo, "slug");
    let base = s(repo, "base_branch");
    match s(&g, "provider").as_str() {
        "bitbucket" => {
            let r = api(&g, "POST", &format!("{BB}/repositories/{slug}/pullrequests"), Some(json!({ "title": title, "description": body,
                "source": { "branch": { "name": branch } }, "destination": { "branch": { "name": base } }, "close_source_branch": true }))).await;
            match r {
                Ok(r) => Ok((s(&r, "id"), s(&r["links"]["html"], "href"))),
                Err(e) => {
                    let q = urlencoding::encode(&format!("source.branch.name=\"{branch}\" AND state=\"OPEN\"")).to_string();
                    let ex = api(&g, "GET", &format!("{BB}/repositories/{slug}/pullrequests?q={q}"), None).await?;
                    let v = &ex["values"][0];
                    if v.is_object() { Ok((s(v, "id"), s(&v["links"]["html"], "href"))) } else { Err(e) }
                }
            }
        }
        "github" => {
            match api(&g, "POST", &format!("{}/repos/{slug}/pulls", gh_api(&g)), Some(json!({ "title": title, "head": branch, "base": base, "body": body }))).await {
                Ok(r) => Ok((s(&r, "number"), s(&r, "html_url"))),
                Err(e) => {
                    let owner = slug.split('/').next().unwrap_or("");
                    let ex = api(&g, "GET", &format!("{}/repos/{slug}/pulls?state=open&head={}", gh_api(&g), urlencoding::encode(&format!("{owner}:{branch}"))), None).await?;
                    let v = &ex[0];
                    if v.is_object() { Ok((s(v, "number"), s(v, "html_url"))) } else { Err(e) }
                }
            }
        }
        _ => {
            let proj = urlencoding::encode(&slug).to_string();
            match api(&g, "POST", &format!("{}/projects/{proj}/merge_requests", gl_api(&g)), Some(json!({ "source_branch": branch, "target_branch": base, "title": title, "description": body, "remove_source_branch": true }))).await {
                Ok(r) => Ok((s(&r, "iid"), s(&r, "web_url"))),
                Err(e) => {
                    let ex = api(&g, "GET", &format!("{}/projects/{proj}/merge_requests?state=opened&source_branch={}", gl_api(&g), urlencoding::encode(branch)), None).await?;
                    let v = &ex[0];
                    if v.is_object() { Ok((s(v, "iid"), s(v, "web_url"))) } else { Err(e) }
                }
            }
        }
    }
}

pub async fn pr_state(repo: &Value, pr: &str) -> R<String> {
    let pr = pr_no(pr)?;
    let g = account_for(repo).ok_or_else(|| anyhow::anyhow!("No git account"))?;
    let slug = s(repo, "slug");
    Ok(match s(&g, "provider").as_str() {
        "bitbucket" => match s(&api(&g, "GET", &format!("{BB}/repositories/{slug}/pullrequests/{pr}"), None).await?, "state").as_str() { "OPEN" => "open", "MERGED" => "merged", _ => "declined" },
        "github" => { let r = api(&g, "GET", &format!("{}/repos/{slug}/pulls/{pr}", gh_api(&g)), None).await?; if b(&r, "merged") { "merged" } else if s(&r, "state") == "open" { "open" } else { "declined" } }
        _ => match s(&api(&g, "GET", &format!("{}/projects/{}/merge_requests/{pr}", gl_api(&g), urlencoding::encode(&slug)), None).await?, "state").as_str() { "opened" => "open", "merged" => "merged", _ => "declined" },
    }.to_string())
}

/// One PR: id, title, description, state (open / merged / declined), url, author, branch, base.
pub async fn get_pr(repo: &Value, pr: &str) -> R<Value> {
    let pr = pr_no(pr)?;
    let g = account_for(repo).ok_or_else(|| anyhow::anyhow!("No git account for {}", s(repo, "label")))?;
    let slug = s(repo, "slug");
    Ok(match s(&g, "provider").as_str() {
        "bitbucket" => {
            let p = api(&g, "GET", &format!("{BB}/repositories/{slug}/pullrequests/{pr}"), None).await?;
            let st = match s(&p, "state").as_str() { "OPEN" => "open", "MERGED" => "merged", _ => "declined" };
            json!({ "id": s(&p, "id"), "title": p["title"], "description": p["description"], "state": st, "url": p["links"]["html"]["href"],
                "author": p["author"]["display_name"], "branch": p["source"]["branch"]["name"], "base": p["destination"]["branch"]["name"], "created": p["created_on"] })
        }
        "github" => {
            let p = api(&g, "GET", &format!("{}/repos/{slug}/pulls/{pr}", gh_api(&g)), None).await?;
            let st = if b(&p, "merged") { "merged" } else if s(&p, "state") == "open" { "open" } else { "declined" };
            json!({ "id": s(&p, "number"), "title": p["title"], "description": p["body"], "state": st, "url": p["html_url"],
                "author": p["user"]["login"], "branch": p["head"]["ref"], "base": p["base"]["ref"], "created": p["created_at"] })
        }
        "gitlab" => {
            let p = api(&g, "GET", &format!("{}/projects/{}/merge_requests/{pr}", gl_api(&g), urlencoding::encode(&slug)), None).await?;
            let st = match s(&p, "state").as_str() { "opened" => "open", "merged" => "merged", _ => "declined" };
            json!({ "id": s(&p, "iid"), "title": p["title"], "description": p["description"], "state": st, "url": p["web_url"],
                "author": p["author"]["name"], "branch": p["source_branch"], "base": p["target_branch"], "created": p["created_at"] })
        }
        _ => anyhow::bail!("This git provider has no pull request API"),
    })
}

/// Change an open PR's title and/or description (None leaves it as it is).
pub async fn update_pull_request(repo: &Value, pr: &str, title: Option<&str>, body: Option<&str>) -> R<()> {
    let pr = pr_no(pr)?;
    let body = body.map(crate::md::portable);
    let g = account_for(repo).ok_or_else(|| anyhow::anyhow!("No git account for {}", s(repo, "label")))?;
    let slug = s(repo, "slug");
    match s(&g, "provider").as_str() {
        "bitbucket" => {
            // Bitbucket's update wants the title every time.
            let cur = api(&g, "GET", &format!("{BB}/repositories/{slug}/pullrequests/{pr}"), None).await?;
            let mut v = json!({ "title": title.map(String::from).unwrap_or(s(&cur, "title")) });
            if let Some(d) = &body { v["description"] = json!(d); }
            api(&g, "PUT", &format!("{BB}/repositories/{slug}/pullrequests/{pr}"), Some(v)).await?;
        }
        "github" => {
            let mut v = json!({});
            if let Some(x) = title { v["title"] = json!(x); }
            if let Some(x) = &body { v["body"] = json!(x); }
            api(&g, "PATCH", &format!("{}/repos/{slug}/pulls/{pr}", gh_api(&g)), Some(v)).await?;
        }
        "gitlab" => {
            let mut v = json!({});
            if let Some(x) = title { v["title"] = json!(x); }
            if let Some(x) = &body { v["description"] = json!(x); }
            api(&g, "PUT", &format!("{}/projects/{}/merge_requests/{pr}", gl_api(&g), urlencoding::encode(&slug)), Some(v)).await?;
        }
        _ => anyhow::bail!("This git provider has no pull request API"),
    }
    Ok(())
}

/// Whether a PR is approved, and by whom. Bitbucket: any participant approved; GitHub: someone's latest review is an
/// approval and nobody's latest asks for changes; GitLab: the merge request's approval rules are met.
pub async fn pr_approval(repo: &Value, pr: &str) -> R<(bool, Vec<String>)> {
    let pr = pr_no(pr)?;
    let g = account_for(repo).ok_or_else(|| anyhow::anyhow!("No git account"))?;
    let slug = s(repo, "slug");
    Ok(match s(&g, "provider").as_str() {
        "bitbucket" => {
            let r = api(&g, "GET", &format!("{BB}/repositories/{slug}/pullrequests/{pr}"), None).await?;
            let who: Vec<String> = r["participants"].as_array().cloned().unwrap_or_default().iter().filter(|p| b(p, "approved")).map(|p| s(&p["user"], "display_name")).collect();
            (!who.is_empty(), who)
        }
        "github" => {
            let reviews = api(&g, "GET", &format!("{}/repos/{slug}/pulls/{pr}/reviews?per_page=100", gh_api(&g)), None).await?;
            let mut latest: std::collections::BTreeMap<String, String> = Default::default();
            for r in reviews.as_array().cloned().unwrap_or_default() {
                let st = s(&r, "state");
                if st == "APPROVED" || st == "CHANGES_REQUESTED" || st == "DISMISSED" { latest.insert(s(&r["user"], "login"), st); }
            }
            let who: Vec<String> = latest.iter().filter(|(_, v)| *v == "APPROVED").map(|(k, _)| k.clone()).collect();
            (!who.is_empty() && !latest.values().any(|v| v == "CHANGES_REQUESTED"), who)
        }
        "gitlab" => {
            let r = api(&g, "GET", &format!("{}/projects/{}/merge_requests/{pr}/approvals", gl_api(&g), urlencoding::encode(&slug)), None).await?;
            let who: Vec<String> = r["approved_by"].as_array().cloned().unwrap_or_default().iter().map(|a| s(&a["user"], "name")).collect();
            (b(&r, "approved") && !who.is_empty(), who)
        }
        _ => anyhow::bail!("This git provider has no pull request API"),
    })
}

/// The git account to read a repo's PRs with: its own, else the first account of the provider its remote is on.
pub fn account_for(repo: &Value) -> Option<Value> {
    if let Some(g) = os(repo, "git_account_id").and_then(|x| get_account(&x)) { return Some(g); }
    account_at(&s(repo, "clone_url"))
}

/// Whether people outside the team can comment on this repo's pull requests (it is public, or that couldn't be read).
pub async fn is_public(repo: &Value) -> bool {
    let Some(g) = account_for(repo) else { return true };
    let slug = s(repo, "slug");
    match s(&g, "provider").as_str() {
        "bitbucket" => api(&g, "GET", &format!("{BB}/repositories/{slug}"), None).await.map(|r| r["is_private"] != json!(true)),
        "github" => api(&g, "GET", &format!("{}/repos/{slug}", gh_api(&g)), None).await.map(|r| r["private"] != json!(true)),
        "gitlab" => api(&g, "GET", &format!("{}/projects/{}", gl_api(&g), urlencoding::encode(&slug)), None).await.map(|r| r["visibility"] != "private"),
        _ => return false,
    }.unwrap_or(true)
}

/// Every open PR in a repo (anyone's): id, title, url, author, branch, base, created, updated, comment_count (when known).
pub async fn open_prs(repo: &Value) -> R<Vec<Value>> {
    let g = account_for(repo).ok_or_else(|| anyhow::anyhow!("No git account for {}", s(repo, "label")))?;
    let slug = s(repo, "slug");
    let arr = |v: Value| v.as_array().cloned().unwrap_or_default();
    Ok(match s(&g, "provider").as_str() {
        "bitbucket" => {
            let mut out = vec![];
            let mut url = Some(format!("{BB}/repositories/{slug}/pullrequests?state=OPEN&pagelen=50"));
            while let Some(u) = url.take() {
                let r = api(&g, "GET", &u, None).await?;
                for p in arr(r["values"].clone()) {
                    out.push(json!({ "id": s(&p, "id"), "title": p["title"], "url": p["links"]["html"]["href"], "author": p["author"]["display_name"],
                        "branch": p["source"]["branch"]["name"], "base": p["destination"]["branch"]["name"], "created": p["created_on"], "updated": p["updated_on"], "comment_count": p["comment_count"],
                        "fork": p["source"]["repository"]["full_name"] != p["destination"]["repository"]["full_name"] }));
                }
                if out.len() < 500 { url = os(&r, "next"); }
            }
            out
        }
        "github" => arr(api(&g, "GET", &format!("{}/repos/{slug}/pulls?state=open&per_page=100", gh_api(&g)), None).await?).iter().map(|p| json!({
            "id": s(p, "number"), "title": p["title"], "url": p["html_url"], "author": p["user"]["login"], "branch": p["head"]["ref"], "base": p["base"]["ref"],
            "created": p["created_at"], "updated": p["updated_at"], "comment_count": Value::Null, "fork": p["head"]["repo"]["full_name"] != p["base"]["repo"]["full_name"] })).collect(),
        _ => arr(api(&g, "GET", &format!("{}/projects/{}/merge_requests?state=opened&per_page=100", gl_api(&g), urlencoding::encode(&slug)), None).await?).iter().map(|p| json!({
            "id": s(p, "iid"), "title": p["title"], "url": p["web_url"], "author": p["author"]["name"], "branch": p["source_branch"], "base": p["target_branch"],
            "created": p["created_at"], "updated": p["updated_at"], "comment_count": p["user_notes_count"], "fork": p["source_project_id"] != p["target_project_id"] })).collect(),
    })
}

/// Bitbucket's raw text tags people as `@{account id}`; the rendered HTML has their names.
fn bb_names(raw: &str, html: &str) -> String {
    static TAG: once_cell::sync::Lazy<regex::Regex> = once_cell::sync::Lazy::new(|| regex::Regex::new(r#"data-atlassian-id="([^"]+)"[^>]*>\s*@?([^<]+)<"#).unwrap());
    if !raw.contains("@{") { return raw.to_string(); }
    TAG.captures_iter(html).fold(raw.to_string(), |t, m| t.replace(&format!("@{{{}}}", &m[1]), &format!("@{}", html_to_text(&m[2]))))
}

pub async fn pr_comments(repo: &Value, pr: &str) -> R<Vec<Value>> {
    let pr = pr_no(pr)?;
    let g = account_for(repo).ok_or_else(|| anyhow::anyhow!("No git account"))?;
    let slug = s(repo, "slug");
    let arr = |v: Value| v.as_array().cloned().unwrap_or_default();
    Ok(match s(&g, "provider").as_str() {
        "bitbucket" => arr(api(&g, "GET", &format!("{BB}/repositories/{slug}/pullrequests/{pr}/comments?pagelen=100"), None).await?["values"].clone())
            .into_iter().filter(|c| !b(c, "deleted")).map(|c| json!({ "id": s(&c, "id"), "author": c["user"]["display_name"], "body": bb_names(&s(&c["content"], "raw"), &s(&c["content"], "html")),
                "path": c["inline"]["path"], "line": if c["inline"]["to"].is_null() { c["inline"]["from"].clone() } else { c["inline"]["to"].clone() }, "old": c["inline"]["to"].is_null(), "created": c["created_on"] })).collect(),
        "github" => {
            let base = format!("{}/repos/{slug}", gh_api(&g));
            let team = |c: &Value| matches!(s(c, "author_association").as_str(), "OWNER" | "MEMBER" | "COLLABORATOR");
            let mut out = vec![];
            for c in arr(api(&g, "GET", &format!("{base}/issues/{pr}/comments?per_page=100"), None).await?) { out.push(json!({ "id": format!("i{}", s(&c, "id")), "author": c["user"]["login"], "body": c["body"], "created": c["created_at"], "team": team(&c) })); }
            for c in arr(api(&g, "GET", &format!("{base}/pulls/{pr}/comments?per_page=100"), None).await?) { out.push(json!({ "id": format!("r{}", s(&c, "id")), "author": c["user"]["login"], "body": c["body"], "path": c["path"], "line": c["line"], "created": c["created_at"], "team": team(&c) })); }
            for r in arr(api(&g, "GET", &format!("{base}/pulls/{pr}/reviews?per_page=100"), None).await?) {
                if !s(&r, "body").is_empty() { out.push(json!({ "id": format!("v{}", s(&r, "id")), "author": r["user"]["login"], "body": format!("[review: {}] {}", s(&r, "state"), s(&r, "body")), "created": r["submitted_at"], "team": team(&r) })); }
            }
            out
        }
        _ => arr(api(&g, "GET", &format!("{}/projects/{}/merge_requests/{pr}/notes?sort=asc&per_page=100", gl_api(&g), urlencoding::encode(&slug)), None).await?)
            .into_iter().filter(|n| !b(n, "system")).map(|n| json!({ "id": s(&n, "id"), "author": n["author"]["username"], "body": n["body"], "path": n["position"]["new_path"], "line": n["position"]["new_line"], "created": n["created_at"] })).collect(),
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn finds_the_check_a_push_is_running() {
        let out = "\n> shop-web@0.0.0 typecheck\n> tsc -b --force\n\n\r\n> shop-web@0.0.0 test\r\n> vitest run\r\n\n RUN  v4.1.11\n";
        assert_eq!(super::hook_step(out).as_deref(), Some("test"));
        assert_eq!(super::hook_step("> vitest run\nTo git@bitbucket.org:a/b.git"), None);
    }
    #[test]
    fn one_word_for_several_builds() {
        assert_eq!(super::build_state(&["passed", "failed", "running"]), "failed");
        assert_eq!(super::build_state(&["passed", "running"]), "running");
        assert_eq!(super::build_state(&["passed", "stopped"]), "passed");
        assert_eq!(super::build_state(&["stopped"]), "none");
        assert_eq!((super::gh_state("completed", "failure"), super::gh_state("in_progress", ""), super::gh_state("completed", "cancelled")), ("failed", "running", "stopped"));
    }
    #[test]
    fn hosts_must_match_exactly() {
        let h = |u: &str| super::host_of(u);
        assert_eq!(h("git@bitbucket.org:a/b.git").as_deref(), Some("bitbucket.org"));
        assert_eq!(h("https://me@github.com/a/b.git").as_deref(), Some("github.com"));
        assert_eq!(h("ssh://git@gitlab.com/a/b").as_deref(), Some("gitlab.com"));
        assert_eq!(h("https://github.com.evil.test/a").as_deref(), Some("github.com.evil.test"));
        assert_eq!(h("https://evil.test/github.com/a").as_deref(), Some("evil.test"));
        for x in ["http://github.com/a/b", "C:\\code\\github.com", "D:/x/y.git", ""] { assert_eq!(h(x), None, "{x}"); }
        let o = |u: &str| super::origin_of(u);
        assert_eq!(o("https://x-token@bitbucket.org"), o("https://bitbucket.org"));
        assert_ne!(o("https://bitbucket.org:8443"), o("https://bitbucket.org"));
        assert_ne!(o("http://bitbucket.org"), o("https://bitbucket.org"));
        assert!(super::pr_no("12").is_ok() && super::pr_no("12/../../x").is_err() && super::pr_no("").is_err());
    }
    #[test]
    fn bitbucket_tags_show_names() {
        let html = r#"<p><span class="ap-mention" data-atlassian-id="712020:ab-1">@Sam Rivera</span> see</p>"#;
        assert_eq!(super::bb_names("@{712020:ab-1} see @{other}", html), "@Sam Rivera see @{other}");
    }
}
