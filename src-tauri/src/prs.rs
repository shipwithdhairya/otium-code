//! Pull requests for the Pull Requests page: the ones Otium Code opened for tickets, plus every other open PR in the
//! projects' repos. Tracks state, approval, comment counts and unread comments (the poller refreshes them and raises a
//! notification when new comments arrive).
use crate::{bus, db, git, pipelines, planner};
use crate::planner::MARKER;
use crate::util::*;
use serde_json::{json, Value};
use std::sync::Mutex;

pub fn key(work_key: &str, repo_id: &str) -> String { format!("{work_key}|{repo_id}") }
fn ext_key(repo_id: &str, pr: &str) -> String { format!("ext:{repo_id}:{pr}") }

/// Why PRs couldn't be read on the last check (e.g. a repo has no git account), shown on the page.
static PROBLEMS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Store one PR's poll. `comments`: all its comments (None: not read this time). New comments from people (not
/// Otium Code's own) become unread and raise a notification; the first sighting of a PR only takes a baseline.
fn upsert(k: &str, meta: &Value, comments: Option<&[Value]>, label: &str) {
    let prev = db::get("SELECT * FROM pr_watch WHERE key = ?1", &[&k]);
    let people: Vec<&Value> = comments.map(|c| c.iter().filter(|c| !s(c, "body").contains(MARKER)).collect()).unwrap_or_default();
    let scope = format!("prnotify:{k}");
    let fresh: Vec<&Value> = people.iter().copied().filter(|c| db::mark_seen(&scope, &s(c, "id"))).collect();
    let first = prev.is_none();
    let unread = prev.as_ref().map(|p| i(p, "unread")).unwrap_or(0) + if first { 0 } else { fresh.len() as i64 };
    let total = if comments.is_some() { people.len() as i64 } else { prev.as_ref().map(|p| i(p, "comments")).unwrap_or(0) };
    let last = people.iter().max_by_key(|c| s(c, "created"));
    let m = |k: &str| os(meta, k);
    db::run("INSERT INTO pr_watch(key, pipeline_id, issue_key, repo_id, pr_id, pr_url, state, comments, unread, last_comment_at, last_author, checked_at, title, author, branch, base, origin, updated)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)
             ON CONFLICT(key) DO UPDATE SET pr_id=excluded.pr_id, pr_url=COALESCE(excluded.pr_url, pr_watch.pr_url), state=excluded.state, comments=excluded.comments,
             unread=excluded.unread, last_comment_at=COALESCE(excluded.last_comment_at, pr_watch.last_comment_at), last_author=COALESCE(excluded.last_author, pr_watch.last_author),
             checked_at=excluded.checked_at, title=COALESCE(excluded.title, pr_watch.title), author=COALESCE(excluded.author, pr_watch.author),
             branch=COALESCE(excluded.branch, pr_watch.branch), base=COALESCE(excluded.base, pr_watch.base), origin=excluded.origin, updated=COALESCE(excluded.updated, pr_watch.updated)",
        &[&k, &m("pipeline_id"), &m("issue_key"), &m("repo_id"), &m("pr_id"), &m("pr_url"), &m("state").unwrap_or("open".into()), &total, &unread,
          &last.map(|c| s(c, "created")), &last.map(|c| s(c, "author")), &now(), &m("title"), &m("author"), &m("branch"), &m("base"), &m("origin"), &m("updated")]);
    if m("state").as_deref() == Some("merged") { db::run("UPDATE pr_watch SET merged_at = ?1 WHERE key = ?2 AND merged_at IS NULL", &[&now(), &k]); }
    if !first && !fresh.is_empty() {
        let n = fresh.len();
        let who: Vec<String> = { let mut v: Vec<String> = fresh.iter().map(|c| s(c, "author")).collect(); v.dedup(); v };
        // A ticket's own comments wait on the Comments page for a decision, when its project watches them.
        let page = if m("origin").as_deref() == Some("agentdeck") && m("pipeline_id").and_then(|p| crate::pipelines::get(&p)).is_some_and(|p| b(&p, "watch_pr_comments")) { "comments" } else { "prs" };
        bus::emit(json!({ "type": "notify", "page": page, "title": format!("{} new comment{} on {label}", n, if n == 1 { "" } else { "s" }),
            "text": format!("{}: {}", who.join(", "), clip(&s(fresh[fresh.len() - 1], "body"), 160)) }));
    }
    bus::invalidate("prs");
}

/// Remembers that this PR belongs to the ticket. Earlier ones of the same ticket and repository stay listed.
pub fn link(pid: &str, issue: &str, repo_id: &str, pr_id: &str, url: Option<&str>, state: &str) {
    db::run("INSERT INTO ticket_prs(repo_id, pr_id, pipeline_id, issue_key, pr_url, state) VALUES(?1,?2,?3,?4,?5,?6)
             ON CONFLICT(repo_id, pr_id) DO UPDATE SET pipeline_id = excluded.pipeline_id, issue_key = excluded.issue_key, pr_url = COALESCE(excluded.pr_url, ticket_prs.pr_url), state = excluded.state",
        &[&repo_id, &pr_id, &pid, &issue, &url, &state]);
}
/// Asks the provider when the tickets' PRs were created, and what became of the ones that are no longer watched.
pub async fn fill_ticket_prs() {
    for r in db::all("SELECT * FROM ticket_prs t WHERE created_at IS NULL OR (COALESCE(state, 'open') = 'open' AND NOT EXISTS (SELECT 1 FROM pr_watch w WHERE w.repo_id = t.repo_id AND w.pr_id = t.pr_id)) ORDER BY random() LIMIT 40", &[]) {
        let Some(repo) = git::get_repo(&s(&r, "repo_id")) else { continue };
        let Ok(pr) = git::get_pr(&repo, &s(&r, "pr_id")).await else { continue };
        let at = Some(chrono_ms(&s(&pr, "created"))).filter(|t| *t > 0);
        db::run("UPDATE ticket_prs SET created_at = COALESCE(?1, created_at), state = ?2 WHERE repo_id = ?3 AND pr_id = ?4", &[&at, &s(&pr, "state"), &s(&r, "repo_id"), &s(&r, "pr_id")]);
    }
}

/// A ticket PR Otium Code opened.
pub fn record(w: &Value, repo: &Value, pr_id: &str, pr_url: Option<&str>, state: &str, comments: Option<&[Value]>) {
    link(&s(w, "pipeline_id"), &s(w, "issue_key"), &s(repo, "id"), pr_id, pr_url, state);
    upsert(&key(&s(w, "key"), &s(repo, "id")), &json!({ "pipeline_id": w["pipeline_id"], "issue_key": w["issue_key"], "repo_id": repo["id"], "pr_id": pr_id,
        "pr_url": pr_url, "state": state, "origin": "agentdeck", "branch": w["branch"] }), comments, &format!("{} ({})", s(w, "issue_key"), s(repo, "label")));
}

/// Every other open PR in the enabled projects' repos (anyone's), refreshed from the provider.
pub async fn poll_others() {
    let mut problems = vec![];
    let mut seen_repos: Vec<String> = vec![];
    let items = planner::work_items();
    let ours: Vec<(String, String)> = items.iter().flat_map(|w| {
        let mut v: Vec<(String, String)> = planner::ticket_repos(w).iter().filter_map(|e| Some((s(e, "repo_id"), os(e, "pr_id")?))).collect();
        // Older tickets have no repo list: their PR is the work item's, in the project's default repo. (With a list, the
        // work item's copy can be out of step, and counting it would stop a ticket's newer PR from being linked.)
        if v.is_empty() { if let (Some(p), Some(pr)) = (pipelines::get(&s(w, "pipeline_id")), os(w, "pr_id")) { if let Some(r) = os(&p, "repo_id") { v.push((r, pr)); } } }
        v
    }).collect();
    for p in pipelines::list() {
        if !b(&p, "enabled") { continue; }
        for rid in pipelines::repos_of(&p) {
            if seen_repos.contains(&rid) { continue; }
            seen_repos.push(rid.clone());
            let Some(repo) = git::get_repo(&rid) else { continue };
            if git::account_for(&repo).is_none() { problems.push(format!("{}: no git account, so its pull requests can't be read", s(&repo, "label"))); continue; }
            git::learn_me(&repo).await;
            let open = match git::open_prs(&repo).await {
                Ok(v) => v,
                Err(e) => { problems.push(format!("{}: {}", s(&repo, "label"), truncate(&e.to_string(), 200))); continue; }
            };
            let mut open_keys = vec![];
            for pr in &open {
                let id = s(pr, "id");
                // A ticket's own PR whose branch differs from the ticket's (linked by 0.3.3/0.3.4): the ticket follows the PR.
                if let Some(w) = items.iter().find(|w| { let t = planner::ticket_repos(w); t.first().is_some_and(|e| s(e, "repo_id") == rid && os(e, "pr_id").as_deref() == Some(id.as_str())) }) {
                    planner::adopt_pr(w, &rid, &id, os(pr, "url").as_deref(), &s(pr, "branch"));
                }
                if ours.iter().any(|(r, x)| r == &rid && x == &id) {
                    // A ticket's PR: keep its title, target and last change current for the Pull Requests page.
                    db::run("UPDATE pr_watch SET title = ?1, base = ?2, updated = ?3, author = ?4 WHERE repo_id = ?5 AND pr_id = ?6 AND origin = 'agentdeck'",
                        &[&os(pr, "title"), &os(pr, "base"), &os(pr, "updated"), &os(pr, "author"), &rid, &id]);
                    continue;
                }
                // A ticket's branch (exactly, or named after the ticket) in one of its projects: adopt it as that ticket's PR.
                let branch = s(pr, "branch").to_lowercase();
                // Never one from a fork: anybody can name a branch there after the ticket.
                let owner = items.iter().filter(|_| !b(pr, "fork")).find(|w| pipelines::get(&s(w, "pipeline_id")).is_some_and(|p| pipelines::repos_of(&p).contains(&rid))
                    && (s(w, "branch").to_lowercase() == branch || branch_names_ticket(&branch, &s(w, "issue_key"))));
                if let Some(w) = owner {
                    if planner::adopt_pr(w, &rid, &id, os(pr, "url").as_deref(), &s(pr, "branch")) {
                        db::run("DELETE FROM pr_watch WHERE key = ?1", &[&ext_key(&rid, &id)]);
                        if let Some(fresh) = planner::work_item(&s(w, "pipeline_id"), &s(w, "issue_key")) {
                            let comments = git::pr_comments(&repo, &id).await.ok();
                            // Comments made before it was linked were never Otium Code's to answer: only newer ones become jobs.
                            let first = planner::ticket_repos(&fresh).first().map(|e| s(e, "repo_id")) == Some(rid.clone());
                            let scope = if first { format!("prcomment:{}", s(&fresh, "key")) } else { format!("prcomment:{}:{rid}", s(&fresh, "key")) };
                            for c in comments.iter().flatten() { db::mark_seen(&scope, &s(c, "id")); }
                            record(&fresh, &repo, &id, os(pr, "url").as_deref(), "open", comments.as_deref());
                            let k = key(&s(&fresh, "key"), &rid);
                            db::run("UPDATE pr_watch SET title = ?1, base = ?2, updated = ?3, author = ?4 WHERE key = ?5", &[&os(pr, "title"), &os(pr, "base"), &os(pr, "updated"), &os(pr, "author"), &k]);
                            if let Ok((ok, who)) = git::pr_approval(&repo, &id).await { approve(&k, ok, &who); }
                        }
                        continue;
                    }
                }
                let k = ext_key(&rid, &id);
                open_keys.push(k.clone());
                let prev = db::get("SELECT * FROM pr_watch WHERE key = ?1", &[&k]);
                // Read comments only when the count or the PR changed (or the provider gives no count).
                let changed = prev.as_ref().map(|x| pr["comment_count"].is_null() || i(x, "comments") != i(pr, "comment_count") || os(x, "updated") != os(pr, "updated")).unwrap_or(true);
                let comments = if changed { git::pr_comments(&repo, &id).await.ok() } else { None };
                upsert(&k, &json!({ "repo_id": rid, "pr_id": id, "pr_url": pr["url"], "state": "open", "origin": "other", "title": pr["title"], "author": pr["author"],
                    "branch": pr["branch"], "base": pr["base"], "updated": pr["updated"] }), comments.as_deref(), &format!("{} #{id}", s(&repo, "label")));
                if changed { if let Ok((ok, who)) = git::pr_approval(&repo, &id).await { approve(&k, ok, &who); } }
            }
            // Ones no longer open: find out whether they were merged or declined.
            let stale = db::all("SELECT * FROM pr_watch WHERE origin = 'other' AND repo_id = ?1 AND state = 'open'", &[&rid]);
            for gone in stale {
                if open_keys.contains(&s(&gone, "key")) { continue; }
                let st = git::pr_state(&repo, &s(&gone, "pr_id")).await.unwrap_or("closed".into());
                db::run("UPDATE pr_watch SET state = ?1, unread = 0 WHERE key = ?2", &[&st, &s(&gone, "key")]);
            }
        }
    }
    fill_ticket_prs().await;
    *PROBLEMS.lock().unwrap() = problems;
    bus::invalidate("prs");
}
/// Whether a branch name carries the ticket key as a whole token: "bugfix/SHOP-94-x" names SHOP-94, not SHOP-945.
fn branch_names_ticket(branch: &str, issue: &str) -> bool {
    let issue = issue.to_lowercase();
    if issue.is_empty() { return false; }
    branch.match_indices(&issue).any(|(at, _)| {
        let before = branch[..at].chars().last();
        let after = branch[at + issue.len()..].chars().next();
        !before.is_some_and(|c| c.is_ascii_alphanumeric()) && !after.is_some_and(|c| c.is_ascii_digit())
    })
}
pub fn problems() -> Vec<String> { PROBLEMS.lock().unwrap().clone() }

fn approve(k: &str, approved: bool, who: &[String]) {
    db::run("UPDATE pr_watch SET approved = ?1, approvers = ?2 WHERE key = ?3", &[&(approved as i64), &who.join(", "), &k]);
    bus::invalidate("prs");
}
/// Store a ticket PR's approval as last seen by the poller (or by a live check).
pub fn set_approval(work_key: &str, repo_id: &str, approved: bool, who: &[String]) { approve(&key(work_key, repo_id), approved, who); }

/// Live check that a ticket's PR in `repo` is approved: conflicts are only resolved (base merged in) after approval,
/// so reviewers review the change itself. Err explains why not.
pub async fn require_approved(w: &Value, repo: &Value, pr: Option<String>) -> R<()> {
    let pr = pr.ok_or_else(|| anyhow::anyhow!("{} has no pull request yet", s(repo, "label")))?;
    let (ok, who) = git::pr_approval(repo, &pr).await.map_err(|e| anyhow::anyhow!("Couldn't check approval of the {} pull request: {e}", s(repo, "label")))?;
    set_approval(&s(w, "key"), &s(repo, "id"), ok, &who);
    if !ok { anyhow::bail!("The {} pull request isn't approved yet; conflicts are resolved only after approval", s(repo, "label")); }
    Ok(())
}

fn row(st: &Value) -> Value {
    json!({ "key": st["key"], "comments": st["comments"], "unread": st["unread"], "last_comment_at": st["last_comment_at"], "last_author": st["last_author"],
        "checked_at": st["checked_at"], "build_state": st["build_state"], "build_url": st["build_url"], "build_name": st["build_name"], "ready": crate::builds::ready(st), "approved": i(st, "approved") == 1, "approvers": st["approvers"] })
}

/// Whether the user's own account opened it. A ticket's PR is theirs unless it is known to be someone else's (a PR that
/// was linked to the ticket).
fn mine(st: &Value, repo: Option<&Value>, ours: bool) -> bool {
    let me = repo.and_then(git::account_for).and_then(|g| os(&g, "me"));
    match (os(st, "author"), me) { (Some(a), Some(me)) => a == me, _ => ours }
}

/// Ticket PRs Otium Code opened (from the tickets' records, so ones not polled yet show too) and everyone else's open
/// PRs in the projects' repos; unread first, then newest activity.
pub fn list() -> Value {
    let mut out = vec![];
    for w in planner::work_items() {
        let mut entries = planner::ticket_repos(&w);
        if entries.is_empty() {
            if let (Some(p), Some(_)) = (pipelines::get(&s(&w, "pipeline_id")), os(&w, "pr_id")) {
                if let Some(r) = os(&p, "repo_id") { entries.push(json!({ "repo_id": r, "pr_id": w["pr_id"], "pr_url": w["pr_url"], "pr_state": w["pr_state"] })); }
            }
        }
        let p = pipelines::get(&s(&w, "pipeline_id"));
        let title = db::get("SELECT title FROM jobs WHERE pipeline_id = ?1 AND issue_key = ?2 AND type IN ('jira_issue','confluence_task') ORDER BY created_at DESC LIMIT 1",
            &[&s(&w, "pipeline_id"), &s(&w, "issue_key")]).map(|j| s(&j, "title"));
        for e in entries {
            let Some(pr) = os(&e, "pr_id") else { continue };
            let repo = git::get_repo(&s(&e, "repo_id"));
            let k = key(&s(&w, "key"), &s(&e, "repo_id"));
            let st = db::get("SELECT * FROM pr_watch WHERE key = ?1", &[&k]).unwrap_or(json!({ "key": k }));
            let mut r = row(&st);
            r["key"] = json!(k);
            for (a, v) in [("pipeline_id", w["pipeline_id"].clone()), ("project", p.as_ref().map(|p| p["label"].clone()).unwrap_or(Value::Null)), ("issue_key", w["issue_key"].clone()),
                ("title", json!(title.clone().unwrap_or(s(&w, "issue_key")))), ("repo_id", e["repo_id"].clone()), ("repo", repo.as_ref().map(|r| r["label"].clone()).unwrap_or(Value::Null)),
                ("base", json!(os(&e, "base").or(repo.as_ref().and_then(|r| os(r, "base_branch"))))), ("branch", w["branch"].clone()), ("thread_id", w["thread_id"].clone()),
                ("pr_id", json!(pr)), ("pr_url", e["pr_url"].clone()), ("state", json!(os(&st, "state").or(os(&e, "pr_state")).unwrap_or("open".into()))),
                ("updated_at", w["updated_at"].clone()), ("origin", json!("agentdeck")), ("mine", json!(mine(&st, repo.as_ref(), true))), ("author", json!("Otium Code"))] { r[a] = v; }
            out.push(r);
        }
    }
    let projects = pipelines::list();
    for st in db::all("SELECT * FROM pr_watch WHERE origin = 'other' AND (state = 'open' OR checked_at > ?1)", &[&(now() - 14 * 86_400_000)]) {
        let rid = s(&st, "repo_id");
        let repo = git::get_repo(&rid);
        let proj: Vec<String> = projects.iter().filter(|p| pipelines::repos_of(p).contains(&rid)).map(|p| s(p, "label")).collect();
        let mut r = row(&st);
        for (a, v) in [("pipeline_id", Value::Null), ("project", json!(proj.first())), ("issue_key", json!(format!("#{}", s(&st, "pr_id")))), ("title", st["title"].clone()),
            ("repo_id", json!(rid)), ("repo", repo.as_ref().map(|r| r["label"].clone()).unwrap_or(Value::Null)), ("base", st["base"].clone()), ("branch", st["branch"].clone()),
            ("thread_id", Value::Null), ("pr_id", st["pr_id"].clone()), ("pr_url", st["pr_url"].clone()), ("state", st["state"].clone()),
            ("updated_at", json!(chrono_ms(&s(&st, "updated")))), ("origin", json!("other")), ("mine", json!(mine(&st, repo.as_ref(), false))), ("author", st["author"].clone())] { r[a] = v; }
        out.push(r);
    }
    out.sort_by(|a, b| {
        let t = |x: &Value| std::cmp::max(chrono_ms(&s(x, "last_comment_at")), i(x, "updated_at"));
        (i(b, "unread") > 0).cmp(&(i(a, "unread") > 0)).then(t(b).cmp(&t(a)))
    });
    json!(out)
}
fn chrono_ms(t: &str) -> i64 { chrono::DateTime::parse_from_rfc3339(t).map(|d| d.timestamp_millis()).unwrap_or(0) }

pub fn mark_read(k: Option<String>) {
    match k { Some(k) => db::run("UPDATE pr_watch SET unread = 0 WHERE key = ?1", &[&k]), None => db::run("UPDATE pr_watch SET unread = 0", &[]) };
    bus::invalidate("prs");
}
pub fn unread_total() -> i64 { db::get("SELECT COALESCE(SUM(unread), 0) AS n FROM pr_watch WHERE state = 'open'", &[]).map(|r| i(&r, "n")).unwrap_or(0) }

/// A PR's comments, read live (oldest first), and marks it read.
pub async fn comments(k: &str) -> R<Value> {
    let (repo, pr) = if let Some(rest) = k.strip_prefix("ext:") {
        let (rid, pr) = rest.rsplit_once(':').ok_or_else(|| anyhow::anyhow!("Bad PR key"))?;
        (git::get_repo(rid).ok_or_else(|| anyhow::anyhow!("Repo not found"))?, pr.to_string())
    } else {
        let (wkey, rid) = k.rsplit_once('|').ok_or_else(|| anyhow::anyhow!("Bad PR key"))?;
        let w = db::get("SELECT * FROM work_items WHERE key = ?1", &[&wkey]).ok_or_else(|| anyhow::anyhow!("Ticket not found"))?;
        let pr = planner::ticket_repos(&w).iter().find(|e| s(e, "repo_id") == rid).and_then(|e| os(e, "pr_id")).or(os(&w, "pr_id")).ok_or_else(|| anyhow::anyhow!("No pull request"))?;
        (git::get_repo(rid).ok_or_else(|| anyhow::anyhow!("Repo not found"))?, pr)
    };
    let mut list = git::pr_comments(&repo, &pr).await?;
    list.sort_by_key(|c| s(c, "created"));
    for c in list.iter_mut() { c["agentdeck"] = json!(s(c, "body").contains(MARKER)); }
    mark_read(Some(k.to_string()));
    Ok(json!(list))
}
