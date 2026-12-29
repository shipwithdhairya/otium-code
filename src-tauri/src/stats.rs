//! What came out of the work: per ticket the time to merge, follow-ups, failures and usage; and what is new since yesterday.
use crate::{bus, db, planner, prs};
use crate::util::*;
use serde_json::{json, Value};
use std::collections::BTreeMap;

const DAY: i64 = 86_400_000;

fn median(mut v: Vec<i64>) -> Option<i64> { if v.is_empty() { return None; } v.sort(); Some(v[v.len() / 2]) }

/// Tickets worked on in the last `days`, newest first, with totals. Unfinished ones are listed however old they are, but
/// don't count in the totals.
pub fn results(days: i64) -> Value {
    let since = now() - days.clamp(1, 3650) * DAY;
    let mut by: BTreeMap<(String, String), Vec<Value>> = BTreeMap::new();
    for j in db::all("SELECT id, pipeline_id, issue_key, type, status, title, url, created_at, started_at, finished_at, error FROM jobs WHERE issue_key IS NOT NULL ORDER BY created_at", &[]) {
        by.entry((s(&j, "pipeline_id"), s(&j, "issue_key"))).or_default().push(j);
    }
    let usage = db::all("SELECT thread_id, SUM(json_extract(content,'$.costUsd')) AS cost, SUM(COALESCE(json_extract(content,'$.usage.output_tokens'),0)) AS out_tokens,
        SUM(COALESCE(json_extract(content,'$.usage.input_tokens'),0) + COALESCE(json_extract(content,'$.usage.cache_creation_input_tokens'),0)) AS in_tokens FROM messages WHERE kind = 'result' GROUP BY thread_id", &[]);
    let mut rows = vec![];
    for ((pid, issue), jobs) in by {
        let last = jobs.iter().map(|j| i(j, "finished_at").max(i(j, "started_at")).max(i(j, "created_at"))).max().unwrap_or(0);
        let recent = last >= since;
        let w = planner::work_item(&pid, &issue).unwrap_or(json!({}));
        let watch = db::all("SELECT state, merged_at FROM pr_watch WHERE key LIKE ?1", &[&format!("{pid}:{issue}|%")]);
        let states: Vec<String> = planner::ticket_repos(&w).iter().filter(|e| os(e, "pr_id").is_some()).map(|e| os(e, "pr_state").unwrap_or("open".into())).collect();
        let is = |k: &str| jobs.iter().filter(|j| s(j, "type") == k).count();
        let started = jobs.iter().filter_map(|j| oi(j, "started_at")).min();
        let merged = !states.is_empty() && states.iter().any(|x| x == "merged") && states.iter().all(|x| x != "open");
        // Known only for merges seen by this version or later.
        let merged_at = if merged { watch.iter().filter_map(|x| oi(x, "merged_at")).max() } else { None };
        let worked: i64 = jobs.iter().filter_map(|j| Some((oi(j, "finished_at")? - oi(j, "started_at")?).max(0))).sum();
        let u = usage.iter().find(|u| Some(s(u, "thread_id")) == os(&w, "thread_id"));
        let any = |x: &str| jobs.iter().any(|j| s(j, "status") == x);
        let state = if any("running") { "running" } else if any("review") { "review" } else if any("queued") || any("pending_approval") { "waiting" } else if merged { "merged" } else if states.iter().any(|x| x == "open") { "open" }
            else if jobs.last().is_some_and(|j| s(j, "status") == "failed") { "failed" } else { "done" };
        if !recent && ["merged", "failed", "done"].contains(&state) { continue; }
        rows.push(json!({ "recent": recent, "pipeline_id": pid, "issue_key": issue, "title": jobs[0]["title"], "url": jobs[0]["url"], "state": state, "last": last, "started": started, "merged_at": merged_at,
            "time_to_merge": merged_at.zip(started).map(|(m, t)| (m - t).max(0)), "worked": worked, "review_rounds": is("pr_comment") + is("review_feedback") + is("jira_comment") + is("comments"), "build_fixes": is("build_failed"),
            "conflicts": is("merge_update"), "failures": jobs.iter().filter(|j| s(j, "status") == "failed").count(), "cost": u.map(|u| u["cost"].clone()), "out_tokens": u.map(|u| u["out_tokens"].clone()), "in_tokens": u.map(|u| u["in_tokens"].clone()),
            "thread_id": w["thread_id"], "prs": db::all("SELECT t.pr_id, t.pr_url, t.state, t.created_at, r.label AS repo FROM ticket_prs t LEFT JOIN repos r ON r.id = t.repo_id WHERE t.pipeline_id = ?1 AND t.issue_key = ?2 ORDER BY t.created_at IS NULL, t.created_at, CAST(t.pr_id AS INTEGER)", &[&pid, &issue]) }));
    }
    rows.sort_by_key(|r| -i(r, "last"));
    let counted: Vec<&Value> = rows.iter().filter(|r| b(r, "recent")).collect();
    let merged: Vec<&Value> = counted.iter().copied().filter(|r| s(r, "state") == "merged").collect();
    let first_time = merged.iter().filter(|r| i(r, "review_rounds") + i(r, "build_fixes") == 0).count();
    json!({ "days": days, "tickets": rows, "totals": { "tickets": counted.len(), "merged": merged.len(), "first_time": first_time,
        "time_to_merge": median(merged.iter().filter_map(|r| oi(r, "time_to_merge")).collect()), "rework": counted.iter().map(|r| i(r, "review_rounds") + i(r, "build_fixes")).sum::<i64>(),
        "failures": counted.iter().map(|r| i(r, "failures")).sum::<i64>(), "cost": counted.iter().filter_map(|r| r["cost"].as_f64()).sum::<f64>() } })
}

/// What finished since `since`, and everything that needs the user now.
pub fn summary(since: i64) -> Value {
    let mut needs: Vec<Value> = vec![];
    let item = |j: &Value, why: &str, kind: &str| json!({ "kind": kind, "job_id": j["id"], "pipeline_id": j["pipeline_id"], "issue_key": j["issue_key"], "title": j["title"], "thread_id": j["thread_id"], "why": why });
    for j in db::all("SELECT * FROM jobs WHERE status = 'review' ORDER BY created_at", &[]) { needs.push(item(&j, "Changes to review", "review")); }
    for j in db::all("SELECT * FROM jobs WHERE status = 'pending_approval' ORDER BY created_at", &[]) { needs.push(item(&j, "Waiting for your approval to start", "planner")); }
    needs.extend(crate::inbox::needs());
    // The latest job of a ticket failed.
    for j in db::all("SELECT * FROM jobs a WHERE status = 'failed' AND finished_at > ?1 AND NOT EXISTS (SELECT 1 FROM jobs b WHERE b.pipeline_id = a.pipeline_id AND b.issue_key = a.issue_key AND b.created_at > a.created_at) ORDER BY finished_at DESC", &[&(now() - 7 * DAY)]) {
        needs.push(item(&j, &format!("Failed: {}", clip(&plain(&s(&j, "error")), 160)), "failed"));
    }
    for w in db::all("SELECT * FROM work_items WHERE held_for IS NOT NULL AND held_for != ''", &[]) {
        if !planner::ticket_repos(&w).iter().any(|e| os(e, "pr_id").is_some() && os(e, "pr_state").map_or(true, |x| x == "open")) { continue; }
        needs.push(json!({ "kind": "decision", "pipeline_id": w["pipeline_id"], "issue_key": w["issue_key"], "thread_id": w["thread_id"], "why": format!("Decision needed: {}", clip(&s(&w, "held_for"), 200)) }));
    }
    let list = prs::list();
    for r in list.as_array().into_iter().flatten().filter(|r| s(r, "origin") == "agentdeck" && s(r, "state") == "open") {
        let it = |why: String| json!({ "kind": "pr", "pipeline_id": r["pipeline_id"], "issue_key": r["issue_key"], "title": r["title"], "url": r["pr_url"], "why": why });
        if b(r, "ready") { needs.push(it(format!("Ready to merge ({})", s(r, "repo")))); }
        else if s(r, "build_state") == "failed" { needs.push(it(format!("Its build failed ({})", s(r, "repo")))); }
    }
    let done = db::all("SELECT id, pipeline_id, issue_key, title, type, status, pr_url, thread_id, finished_at, error FROM jobs WHERE status = 'done' AND finished_at > ?1 ORDER BY finished_at DESC", &[&since]);
    let merged = db::all("SELECT issue_key, pr_url, merged_at FROM pr_watch WHERE origin = 'agentdeck' AND merged_at > ?1 ORDER BY merged_at DESC", &[&since]);
    json!({ "since": since, "needs": needs, "done": done, "merged": merged })
}

/// Once a day, from the hour chosen in Settings: a notice with what finished since the day before and what needs the user.
pub async fn morning_worker() {
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        let hour = db::get_setting("summary_hour", "9");
        let Ok(hour) = hour.parse::<u32>() else { continue }; // "off"
        let t = chrono::Local::now();
        let today = t.format("%Y-%m-%d").to_string();
        if chrono::Timelike::hour(&t) < hour || db::get_setting("summary_day", "") == today { continue; }
        db::set_setting("summary_day", &today);
        let v = summary(now() - DAY);
        let n = |k: &str| v[k].as_array().map(|a| a.len()).unwrap_or(0);
        if n("needs") + n("done") + n("merged") == 0 { continue; }
        let list: Vec<String> = v["needs"].as_array().unwrap().iter().take(3).map(|x| s(x, "issue_key")).collect();
        bus::emit(json!({ "type": "notify", "page": "results", "title": "Since Yesterday",
            "text": format!("{} job{} finished, {} merged. {}", n("done"), if n("done") == 1 { "" } else { "s" }, n("merged"),
                if list.is_empty() { "Nothing needs you.".to_string() } else { format!("{} need{} you: {}{}", n("needs"), if n("needs") == 1 { "s" } else { "" }, list.join(", "), if n("needs") > 3 { "…" } else { "" }) }) }));
    }
}
