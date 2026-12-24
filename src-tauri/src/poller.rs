//! Continuously polls Jira (assigned tickets + their comments), Confluence (assigned tasks) and open PRs
//! (review comments), and feeds anything new into the Planner.
use crate::planner::{self, NewJob, MARKER};
use crate::{atlassian, bus, db, git, pipelines};
use crate::db::{get_setting, mark_seen};
use crate::util::*;
use once_cell::sync::Lazy;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

static POLLING: AtomicBool = AtomicBool::new(false);
static LAST_RUN: AtomicI64 = AtomicI64::new(0);
static LOCK: Lazy<tokio::sync::Mutex<()>> = Lazy::new(|| tokio::sync::Mutex::new(()));

pub fn status() -> Value { json!({ "polling": POLLING.load(Ordering::SeqCst), "lastRun": LAST_RUN.load(Ordering::SeqCst) }) }

pub async fn worker() {
    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    loop {
        crate::awake::settled().await;
        poll_all().await;
        let secs = get_setting("poll_seconds", "90").parse::<u64>().unwrap_or(90).max(30);
        tokio::time::sleep(std::time::Duration::from_secs(secs)).await;
    }
}

pub async fn poll_all() {
    let Ok(_guard) = LOCK.try_lock() else { return };
    POLLING.store(true, Ordering::SeqCst);
    let last = LAST_RUN.load(Ordering::SeqCst);
    let since = if last > 0 { last - 5 * 60_000 } else { 0 }; // overlap to tolerate clock skew
    for p in pipelines::list() {
        if !b(&p, "enabled") { continue; }
        let Some(a) = os(&p, "atlassian_account_id").and_then(|x| atlassian::get(&x)) else { continue };
        if !b(&a, "poll_enabled") { continue; }
        let aid = s(&a, "id");
        match poll_pipeline(&p, &a, since).await {
            Ok(()) => { db::run("UPDATE atlassian_accounts SET last_poll_at = ?1, last_poll_error = NULL WHERE id = ?2", &[&now(), &aid]); }
            Err(e) => {
                db::run("UPDATE atlassian_accounts SET last_poll_at = ?1, last_poll_error = ?2 WHERE id = ?3", &[&now(), &truncate(&crate::util::plain(&e.to_string()), 500), &aid]);
                bus::log("warn", format!("Polling \"{}\" failed: {e}", s(&p, "label")));
            }
        }
    }
    poll_prs().await;
    crate::prs::poll_others().await;
    LAST_RUN.store(now(), Ordering::SeqCst);
    POLLING.store(false, Ordering::SeqCst);
    bus::invalidate("accounts");
}

async fn poll_pipeline(p: &Value, a: &Value, since: i64) -> R<()> {
    let pid = s(p, "id");
    let baseline = !b(p, "baselined"); // first poll only records what exists, so old backlog doesn't flood the planner
    if b(p, "watch_jira") || b(p, "watch_jira_comments") {
        let extra = os(p, "jql_filter").map(|f| f.trim().to_string()).filter(|f| !f.is_empty()).map(|f| format!(" AND ({f})")).unwrap_or_default();
        let jql = format!("assignee = currentUser() AND statusCategory != Done{extra} ORDER BY updated DESC");
        let res = atlassian::search_issues(a, &jql, 50, None).await?;
        for issue in res["issues"].as_array().cloned().unwrap_or_default() {
            let key = s(&issue, "key");
            let is_new = mark_seen(&format!("jira:{pid}"), &key);
            planner::set_priority(&pid, &key, issue["priority"].as_str()); // follow priority changes made in Jira
            if b(p, "watch_jira") && is_new && !baseline {
                planner::enqueue(NewJob { pipeline_id: pid.clone(), kind: "jira_issue".into(), source_key: key.clone(), issue_key: key.clone(),
                    title: format!("{key}: {}", s(&issue, "summary")), url: os(&issue, "url"), payload: json!({}), manual: false, priority: os(&issue, "priority") })?;
            }
            // Comments: only for tickets Otium Code already worked on (otherwise the ticket job reads all comments itself).
            if !b(p, "watch_jira_comments") { continue; }
            let updated = chrono::DateTime::parse_from_str(&s(&issue, "updated"), "%Y-%m-%dT%H:%M:%S%.3f%z").map(|d| d.timestamp_millis()).unwrap_or(i64::MAX);
            if !baseline && since > 0 && updated < since { continue; }
            let work = planner::work_item(&pid, &key);
            let comments = atlassian::list_issue_comments(a, &key).await?;
            let fresh: Vec<Value> = comments.into_iter().filter(|c| mark_seen(&format!("jiracomment:{pid}"), &s(c, "id")))
                .filter(|c| !html_to_text(&s(c, "html")).contains(MARKER)).collect();
            if baseline || work.as_ref().and_then(|w| os(w, "branch")).is_none() || fresh.is_empty() { continue; }
            let n = fresh.len();
            planner::enqueue(NewJob {
                pipeline_id: pid.clone(), kind: "jira_comment".into(),
                source_key: format!("{key}#{}", fresh.iter().map(|c| s(c, "id")).collect::<Vec<_>>().join(",")), issue_key: key.clone(),
                title: format!("{key}: {n} new comment{}", if n > 1 { "s" } else { "" }), url: os(&issue, "url"),
                payload: json!({ "comments": fresh.iter().map(|c| json!({ "id": c["id"], "author": c["author"], "created": c["created"], "text": html_to_text(&s(c, "html")) })).collect::<Vec<_>>() }),
                manual: false, priority: os(&issue, "priority"),
            })?;
        }
    }
    if b(p, "watch_confluence") {
        for t in atlassian::my_confluence_tasks(a).await? {
            if !mark_seen(&format!("conftask:{pid}"), &s(&t, "id")) || baseline { continue; }
            let key = format!("CONF-{}", s(&t, "id"));
            planner::enqueue(NewJob { pipeline_id: pid.clone(), kind: "confluence_task".into(), source_key: key.clone(), issue_key: key.clone(),
                title: format!("{key}: {}", clip(&s(&t, "text"), 80)),
                url: os(&t, "pageId").map(|pg| format!("{}/wiki/pages/viewpage.action?pageId={pg}", s(a, "site_url"))), payload: json!({ "task": t }), manual: false, priority: None })?;
        }
    }
    if baseline {
        db::run("UPDATE pipelines SET baselined = 1 WHERE id = ?1", &[&pid]);
        bus::log("info", format!("Rule \"{}\": baseline recorded; new tickets/comments from now on go to the planner", s(p, "label")));
    }
    Ok(())
}

/// Poll every PR now (the Pull Requests page's Refresh).
pub async fn refresh_prs() { poll_prs().await; crate::prs::poll_others().await; }

async fn poll_prs() {
    for w in planner::work_items() {
        let Some(p) = pipelines::get(&s(&w, "pipeline_id")) else { continue };
        if !b(&p, "enabled") { continue; }
        let watch = b(&p, "watch_pr_comments");
        let (pid, issue) = (s(&p, "id"), s(&w, "issue_key"));
        // Every pull request of the ticket: one per repo it changed (older tickets: the one on the work item).
        let mut prs: Vec<(Value, String, Option<String>)> = planner::ticket_repos(&w).iter()
            .filter_map(|e| Some((git::get_repo(&s(e, "repo_id"))?, os(e, "pr_id")?, os(e, "pr_url")))).filter(|_| true).collect();
        let listed = !prs.is_empty();
        if !listed {
            if let (Some(pr), Some(repo)) = (os(&w, "pr_id"), os(&p, "repo_id").and_then(|r| git::get_repo(&r))) {
                if os(&w, "pr_state").map(|x| x == "open").unwrap_or(true) { prs.push((repo, pr, os(&w, "pr_url"))); }
            }
        }
        for (repo, pr, url) in prs {
            let rid = s(&repo, "id");
            if listed && planner::ticket_repos(&w).iter().any(|e| s(e, "repo_id") == rid && os(e, "pr_state").map(|x| x != "open").unwrap_or(false)) { continue; }
            let r: R<()> = async {
                let state = git::pr_state(&repo, &pr).await?;
                if state != "open" {
                    crate::prs::record(&w, &repo, &pr, url.as_deref(), &state, None);
                    planner::set_pr_state(&pid, &issue, &rid, &state, !listed);
                    bus::log("info", format!("PR for {issue} in {} is {state}; no longer watching it", s(&repo, "label")));
                    return Ok(());
                }
                // Older tickets keep their seen-comment scope; added repos get their own.
                let scope = if listed && planner::ticket_repos(&w).first().map(|e| s(e, "repo_id")) != Some(rid.clone()) { format!("prcomment:{}:{rid}", s(&w, "key")) } else { format!("prcomment:{}", s(&w, "key")) };
                let all = git::pr_comments(&repo, &pr).await?;
                crate::prs::record(&w, &repo, &pr, url.as_deref(), "open", Some(&all));
                if let Ok((ok, who)) = git::pr_approval(&repo, &pr).await { crate::prs::set_approval(&s(&w, "key"), &rid, ok, &who); }
                if let Err(e) = crate::builds::poll(&w, &repo, &pr, url.as_deref(), &p).await { bus::log("info", format!("{issue}: builds of its pull request in {} couldn't be read: {e}", s(&repo, "label"))); }
                if !watch { return Ok(()); }
                let fresh: Vec<Value> = all.into_iter()
                    .filter(|c| mark_seen(&scope, &s(c, "id"))).filter(|c| !s(c, "body").contains(MARKER)).collect();
                if fresh.is_empty() { return Ok(()); }
                let n = fresh.len();
                // On a public repo anyone can comment: what people outside the team ask for waits for your approval.
                let outside = fresh.iter().any(|c| !b(c, "team")) && git::is_public(&repo).await;
                planner::enqueue(NewJob {
                    pipeline_id: pid.clone(), kind: "pr_comment".into(),
                    source_key: format!("{issue}#pr{pr}:{}", fresh.iter().map(|c| s(c, "id")).collect::<Vec<_>>().join(",")), issue_key: issue.clone(),
                    title: format!("{issue}: {n} PR comment{} ({})", if n > 1 { "s" } else { "" }, s(&repo, "label")), url: url.clone(),
                    payload: json!({ "comments": fresh, "pr_url": url, "repo": s(&repo, "label"), "needs_approval": outside }), manual: false, priority: None,
                })?;
                Ok(())
            }.await;
            if let Err(e) = r { bus::log("warn", format!("PR poll for {issue} failed: {e}")); }
        }
    }
}
