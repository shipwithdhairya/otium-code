//! Follows a ticket's pull request until it merges: how its builds (Bitbucket Pipelines, GitHub checks, GitLab pipelines)
//! end, a job to fix one that failed, and a notice when the pull request is ready to merge.
use crate::{bus, db, git, planner};
use crate::util::*;
use serde_json::{json, Value};

/// Fix attempts for one pull request before it is left to you (counted again once a build passes).
const MAX_FIXES: i64 = 2;

/// Reads a ticket PR's builds and acts on a change. Called at every check for new work, for open PRs.
pub async fn poll(w: &Value, repo: &Value, pr: &str, url: Option<&str>, p: &Value) -> R<()> {
    let (pid, issue, rid) = (s(p, "id"), s(w, "issue_key"), s(repo, "id"));
    let key = format!("{}|{rid}", s(w, "key"));
    let Some(prev) = db::get("SELECT * FROM pr_watch WHERE key = ?1", &[&key]) else { return Ok(()) };
    let now_b = git::pr_builds(repo, pr).await?;
    let (state, head) = (s(&now_b, "state"), s(&now_b, "head"));
    let same = os(&prev, "build_state").as_deref() == Some(state.as_str()) && os(&prev, "build_head").as_deref() == Some(head.as_str());
    let bad = now_b["failed"].as_array().cloned().unwrap_or_default();
    if !same {
        db::run("UPDATE pr_watch SET build_state = ?1, build_head = ?2, build_url = ?3, build_name = ?4 WHERE key = ?5",
            &[&state, &head, &bad.first().and_then(|x| os(x, "url")).or(os(&now_b, "url")), &bad.iter().map(|x| s(x, "name")).collect::<Vec<_>>().join(", "), &key]);
        if state == "passed" { db::run("UPDATE pr_watch SET build_fixes = 0 WHERE key = ?1", &[&key]); }
        bus::invalidate("prs");
        // Failures from before this was installed (or first seen long after the fact) aren't acted on by themselves.
        let since = db::get_setting("builds_since", "0").parse::<i64>().unwrap_or(0);
        let recent = os(&now_b, "updated").and_then(|t| chrono::DateTime::parse_from_rfc3339(&t).ok()).map_or(true, |t| t.timestamp_millis() >= since);
        if state == "failed" && recent {
            let tries = i(&prev, "build_fixes");
            let names = bad.iter().map(|x| s(x, "name")).collect::<Vec<_>>().join(", ");
            let label = s(repo, "label");
            if b(p, "fix_builds") && tries < MAX_FIXES {
                let mut parts = vec![];
                for f in bad.iter().take(3) {
                    let log = match git::build_log(repo, &head, f).await { Ok(l) if !l.trim().is_empty() => tail(l.trim(), 12_000), Ok(_) => "(the log is empty)".into(), Err(e) => format!("(the log couldn't be read: {})", clip(&e.to_string(), 200)) };
                    parts.push(json!({ "name": f["name"], "url": f["url"], "log": log }));
                }
                db::run("UPDATE pr_watch SET build_fixes = build_fixes + 1 WHERE key = ?1", &[&key]);
                planner::enqueue(planner::NewJob { pipeline_id: pid, kind: "build_failed".into(), source_key: format!("{issue}#build:{rid}:{head}"), issue_key: issue.clone(),
                    title: format!("{issue}: build failed ({label})"), url: url.map(String::from), manual: false, priority: None,
                    payload: json!({ "builds": parts, "repo": label, "pr_url": url, "commit": head }) })?;
            } else {
                bus::emit(json!({ "type": "notify", "page": "prs", "title": format!("Build Failed: {issue}"),
                    "text": if tries >= MAX_FIXES && b(p, "fix_builds") { format!("{label}: {names}. It still fails after {MAX_FIXES} attempts to fix it, so it's left to you.") } else { format!("{label}: {names}") } }));
            }
        }
    }
    // Ready: approved, no failed or running build, nothing unread. Told once per commit.
    if let Some(r) = db::get("SELECT * FROM pr_watch WHERE key = ?1", &[&key]) {
        let ready = ready(&r);
        if ready && os(&r, "ready_head").as_deref() != Some(head.as_str()) {
            db::run("UPDATE pr_watch SET ready_head = ?1 WHERE key = ?2", &[&head, &key]);
            bus::log("info", format!("{issue}: the pull request in {} is ready to merge", s(repo, "label")));
            bus::emit(json!({ "type": "notify", "page": "prs", "title": format!("Ready to Merge: {issue}"), "text": format!("{}: approved{}", s(repo, "label"), if state == "passed" { ", and its builds passed" } else { "" }) }));
        }
    }
    Ok(())
}

/// Whether an open PR (a pr_watch row) only needs merging.
pub fn ready(r: &Value) -> bool {
    os(r, "state").as_deref() == Some("open") && i(r, "approved") == 1 && i(r, "unread") == 0 && matches!(os(r, "build_state").as_deref(), Some("passed" | "none"))
}
