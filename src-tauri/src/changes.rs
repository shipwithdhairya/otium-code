//! The Review page: everything a ticket changes, in all its repos, before (or after) it is pushed. Comments on lines go
//! back to the agent as a job; approving pushes exactly the files that were shown.
use crate::{bus, db, git, pipelines, planner, proc};
use crate::util::*;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;

/// Longest diff of one file sent to the page.
const MAX_PATCH: usize = 400_000;

/// The worktree's files as they are now (uncommitted and new ones too) as a git tree, made through a copy of the index so
/// the agent's own index is left alone.
pub async fn snapshot(wt: &Path) -> R<String> {
    let index = wt.join(git::git(&["rev-parse", "--git-path", "index"], wt, None).await?);
    let tmp = db::data_dir().join("locks").join(format!("{}.index", uid("review-")));
    std::fs::create_dir_all(tmp.parent().unwrap())?;
    if index.exists() { std::fs::copy(&index, &tmp)?; }
    let _tmp = git::Temp(tmp.clone());
    let env = vec![("GIT_INDEX_FILE".to_string(), Some(tmp.to_string_lossy().to_string()))];
    let run = |args: &[&str]| { let a: Vec<String> = args.iter().map(|x| x.to_string()).collect(); let env = env.clone(); async move { proc::capture("git", &a, &env, Some(wt), None, 120).await } };
    let r = run(&["add", "-A"]).await;
    if r.code != 0 { anyhow::bail!("Couldn't read the changes: {}", truncate(r.err.trim(), 400)); }
    let r = run(&["write-tree"]).await;
    if r.code != 0 { anyhow::bail!("Couldn't read the changes: {}", truncate(r.err.trim(), 400)); }
    Ok(r.out.trim().to_string())
}

/// Changed files between two trees: path, old_path (renames), blob, status (added / modified / deleted / renamed), lines added and removed.
async fn files(wt: &Path, from: &str, tree: &str) -> R<Vec<Value>> {
    // ":<mode> <mode> <blob> <blob> <status>", then the path (for a rename the old and the new one).
    let raw = git::git(&["diff", "--raw", "--abbrev=40", "-z", "-M", from, tree], wt, None).await?;
    let mut kind: HashMap<String, (&str, Option<String>, String)> = HashMap::new();
    let mut it = raw.split('\0').filter(|x| !x.is_empty());
    while let Some(rec) = it.next() {
        let f: Vec<&str> = rec.trim_start_matches(':').split(' ').collect();
        let (Some(blob), Some(st), Some(first)) = (f.get(3), f.get(4), it.next()) else { break };
        let blob = blob.to_string();
        match st.chars().next() {
            Some('R' | 'C') => { if let Some(new) = it.next() { kind.insert(new.into(), ("renamed", Some(first.into()), blob)); } }
            Some('A') => { kind.insert(first.into(), ("added", None, blob)); }
            Some('D') => { kind.insert(first.into(), ("deleted", None, blob)); }
            _ => { kind.insert(first.into(), ("modified", None, blob)); }
        }
    }
    let stat = git::git(&["diff", "--numstat", "-z", "-M", from, tree], wt, None).await?;
    let mut out = vec![];
    let mut it = stat.split('\0');
    while let Some(rec) = it.next() {
        let mut f = rec.splitn(3, '\t');
        let (Some(add), Some(rem), Some(path)) = (f.next(), f.next(), f.next()) else { continue };
        // A rename has an empty path here, then the old and the new one.
        let path = if path.is_empty() { it.next(); it.next().unwrap_or("") } else { path };
        let (status, old, blob) = kind.get(path).cloned().unwrap_or(("modified", None, String::new()));
        out.push(json!({ "path": path, "old_path": old, "status": status, "blob": blob, "binary": add == "-", "additions": add.parse::<i64>().unwrap_or(0), "deletions": rem.parse::<i64>().unwrap_or(0) }));
    }
    Ok(out)
}

fn key(pid: &str, issue: &str) -> String { format!("{pid}:{issue}") }
fn comments(pid: &str, issue: &str) -> Vec<Value> { db::all("SELECT * FROM review_comments WHERE work_key = ?1 AND state != 'dismissed' ORDER BY created_at", &[&key(pid, issue)]) }

/// The job of this ticket that waits for the user's review, if any.
pub fn waiting(pid: &str, issue: &str) -> Option<Value> {
    db::get("SELECT * FROM jobs WHERE pipeline_id = ?1 AND issue_key = ?2 AND status = 'review' ORDER BY created_at DESC LIMIT 1", &[&pid, &issue])
}

pub async fn view(pid: &str, issue: &str) -> R<Value> {
    let (w, wts) = planner::ticket_worktrees(pid, issue)?;
    let entries = planner::ticket_repos(&w);
    let mut repos = vec![];
    for (n, r, wt) in wts {
        let e = entries.get(n).cloned().unwrap_or(json!({}));
        let mut v = json!({ "repo_id": r["id"], "label": r["label"], "base": r["base_branch"], "worktree": wt.to_string_lossy(), "pr_url": e["pr_url"], "pr_state": e["pr_state"], "files": [] });
        let read = async {
            let from = git::git(&["merge-base", &format!("refs/remotes/agentdeck/{}", s(&r, "base_branch")), "HEAD"], &wt, None).await?;
            let tree = snapshot(&wt).await?;
            let files = files(&wt, &from, &tree).await?;
            Ok::<_, anyhow::Error>((from, tree, files))
        }.await;
        match read { Ok((from, tree, f)) => { v["from"] = json!(from); v["tree"] = json!(tree); v["files"] = json!(f); } Err(x) => v["error"] = json!(x.to_string()) }
        repos.push(v);
    }
    let first = db::get("SELECT title, url FROM jobs WHERE pipeline_id = ?1 AND issue_key = ?2 ORDER BY created_at LIMIT 1", &[&pid, &issue]).unwrap_or(json!({}));
    let job = db::get("SELECT id, status, note, type FROM jobs WHERE pipeline_id = ?1 AND issue_key = ?2 AND status IN ('running','queued','pending_approval') ORDER BY CASE status WHEN 'running' THEN 0 ELSE 1 END LIMIT 1", &[&pid, &issue]);
    let held = waiting(pid, issue);
    let summary = held.as_ref().and_then(|j| serde_json::from_str::<Value>(&s(j, "payload")).ok()).map(|p| p["held"]["text"].clone());
    Ok(json!({ "pipeline_id": pid, "issue_key": issue, "title": first["title"], "url": first["url"], "branch": w["branch"], "thread_id": w["thread_id"], "repos": repos,
        "comments": comments(pid, issue), "job": job, "waiting": held.map(|j| json!({ "id": j["id"], "error": j["error"] })), "summary": summary, "proof": crate::proof::view(pid, issue),
        "review_first": pipelines::get(pid).is_some_and(|p| b(&p, "review_first")) }))
}

/// Each changed repo of a ticket: the repo, its worktree and its whole diff (long ones cut, and said so).
pub async fn diffs(pid: &str, issue: &str) -> R<Vec<(Value, std::path::PathBuf, String)>> {
    let mut out = vec![];
    for (_, r, wt) in planner::ticket_worktrees(pid, issue)?.1 {
        let from = git::git(&["merge-base", &format!("refs/remotes/agentdeck/{}", s(&r, "base_branch")), "HEAD"], &wt, None).await?;
        let tree = snapshot(&wt).await?;
        let d = git::git(&["diff", "--no-color", "--no-ext-diff", "--no-textconv", "-M", "--unified=6", &from, &tree], &wt, None).await?;
        if d.trim().is_empty() { continue; }
        let cut = d.chars().count() > MAX_PATCH;
        out.push((r, wt, if cut { format!("{}\n[The rest of this diff is left out: it is too long. Read the files themselves.]", truncate(&d, MAX_PATCH)) } else { d }));
    }
    Ok(out)
}

fn is_hash(x: &str) -> bool { (x.len() == 40 || x.len() == 64) && x.chars().all(|c| c.is_ascii_hexdigit()) }

/// One file's diff between the trees `view` returned.
pub async fn patch(pid: &str, issue: &str, q: &Value) -> R<Value> {
    let (from, tree) = (s(q, "from"), s(q, "tree"));
    if !is_hash(&from) || !is_hash(&tree) { anyhow::bail!("Bad request"); }
    let (_, wts) = planner::ticket_worktrees(pid, issue)?;
    let (_, _, wt) = wts.into_iter().find(|(_, r, _)| s(r, "id") == s(q, "repo_id")).ok_or_else(|| anyhow::anyhow!("That repository isn't part of this ticket"))?;
    let path = format!(":(literal,top){}", s(q, "path"));
    let old = os(q, "old_path").map(|o| format!(":(literal,top){o}"));
    let mut args = vec!["diff", "--no-color", "--no-ext-diff", "--no-textconv", "-M", "--unified=4", &from, &tree, "--", &path];
    if let Some(o) = &old { args.push(o); }
    let text = git::git(&args, &wt, None).await?;
    Ok(if text.len() > MAX_PATCH { json!({ "tooLarge": true, "patch": "" }) } else { json!({ "patch": text }) })
}

pub fn add_comment(pid: &str, issue: &str, c: &Value) -> R<Value> {
    let body = s(c, "body").trim().to_string();
    if body.is_empty() { anyhow::bail!("Write a comment first"); }
    let id = uid("rc_");
    db::run("INSERT INTO review_comments(id, work_key, repo_id, path, side, line, code, body, author, state, created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,'you','draft',?9)",
        &[&id, &key(pid, issue), &s(c, "repo_id"), &os(c, "path"), &s(c, "side"), &oi(c, "line"), &truncate(&s(c, "code"), 400), &truncate(&body, 8000), &now()]);
    bus::invalidate("reviews");
    Ok(db::get("SELECT * FROM review_comments WHERE id = ?1", &[&id]).unwrap_or(Value::Null))
}
/// Passes a remark of the other AI on to the agent with the next comments, or takes it back.
pub fn choose_comment(id: &str, on: bool) {
    let (from, to) = if on { ("note", "draft") } else { ("draft", "note") };
    db::run("UPDATE review_comments SET state = ?1 WHERE id = ?2 AND state = ?3 AND author != 'you'", &[&to, &id, &from]);
    bus::invalidate("reviews");
}
pub fn delete_comment(id: &str) {
    db::run("UPDATE review_comments SET state = 'dismissed' WHERE id = ?1 AND state != 'sent'", &[&id]);
    bus::invalidate("reviews");
}

/// Sends the comments not sent yet to the agent, as a job on the ticket.
pub fn send(pid: &str, issue: &str) -> R<Value> {
    planner::work_item(pid, issue).ok_or_else(|| anyhow::anyhow!("{issue} has no work in progress"))?;
    let drafts: Vec<Value> = comments(pid, issue).into_iter().filter(|c| s(c, "state") == "draft").collect();
    if drafts.is_empty() { anyhow::bail!("There are no comments to send"); }
    let list: Vec<Value> = drafts.iter().map(|c| json!({ "repo": git::get_repo(&s(c, "repo_id")).map(|r| s(&r, "label")), "path": c["path"], "line": c["line"], "side": c["side"], "code": c["code"], "body": c["body"] })).collect();
    let n = list.len();
    let job = planner::enqueue(planner::NewJob { pipeline_id: pid.into(), kind: "review_feedback".into(), source_key: format!("{issue}#review:{}", now()), issue_key: issue.into(),
        title: format!("{issue}: {n} review comment{} from you", if n == 1 { "" } else { "s" }), url: None, payload: json!({ "comments": list }), manual: true, priority: None })?;
    planner::action(&s(&job, "id"), "top")?;
    for c in &drafts { db::run("UPDATE review_comments SET state = 'sent' WHERE id = ?1", &[&s(c, "id")]); }
    bus::invalidate("reviews");
    Ok(job)
}

/// Approves the shown files (`trees`: repo id → tree from `view`) and queues the push. Refused when they have changed since.
pub async fn approve(pid: &str, issue: &str, trees: &Value) -> R<()> {
    let job = waiting(pid, issue).ok_or_else(|| anyhow::anyhow!("{issue} isn't waiting for a review"))?;
    if comments(pid, issue).iter().any(|c| s(c, "state") == "draft") { anyhow::bail!("You have comments that weren't sent. Send them to the agent, or delete them, before you approve."); }
    let (_, wts) = planner::ticket_worktrees(pid, issue)?;
    for (_, r, wt) in &wts {
        if os(trees, &s(r, "id")) != Some(snapshot(wt).await?) { anyhow::bail!("{} changed since you opened this page. Reload to see the latest changes.", s(r, "label")); }
    }
    let mut p: Value = serde_json::from_str(&s(&job, "payload")).unwrap_or(json!({}));
    p["held"]["trees"] = trees.clone();
    // The other AI's remarks were seen; ones that weren't sent need no answer any more.
    db::run("UPDATE review_comments SET state = 'dismissed' WHERE work_key = ?1 AND state = 'note'", &[&key(pid, issue)]);
    db::run("UPDATE jobs SET status = 'queued', payload = ?1, error = NULL, finished_at = NULL WHERE id = ?2", &[&p.to_string(), &s(&job, "id")]);
    planner::action(&s(&job, "id"), "top")
}
