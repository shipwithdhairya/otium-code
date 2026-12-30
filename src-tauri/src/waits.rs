//! Tickets that wait for another one: Jira says "is blocked by", and that other ticket isn't finished yet.
use crate::{atlassian, db, pipelines, planner};
use crate::util::*;
use once_cell::sync::Lazy;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

/// How long the links read from Jira are used before they are read again.
const FRESH: i64 = 3 * 60_000;
/// After this many failed tries a ticket no longer waits for Jira's answer.
const TRIES: u32 = 3;

#[derive(Default, Clone)]
struct Links { at: i64, fails: u32, known: bool, by: Vec<Value> }
/// By project and ticket.
static SEEN: Lazy<Mutex<HashMap<String, Links>>> = Lazy::new(|| Mutex::new(HashMap::new()));

/// The link as Jira words it, seen from the ticket that waits.
fn is_wait(relation: &str) -> bool { let r = relation.trim().to_lowercase(); r.contains("blocked by") || r.starts_with("depends on") || r.starts_with("is dependent on") }

/// Only the first work on a ticket waits: not comments, and not work that had begun or that you started yourself.
fn applies(job: &Value) -> bool { s(job, "type") == "jira_issue" && job["started_at"].is_null() && !b(job, "start_now") && ["queued", "pending_approval"].contains(&s(job, "status").as_str()) }
fn key(job: &Value) -> String { format!("{}:{}", s(job, "pipeline_id"), s(job, "issue_key")) }
fn account(job: &Value) -> Option<Value> { pipelines::get(&s(job, "pipeline_id")).and_then(|p| os(&p, "atlassian_account_id")).and_then(|a| atlassian::get(&a)) }

/// Reads the ticket's links if they aren't known or are old. False: not known yet, ask again later.
pub async fn look(job: &Value) -> bool {
    if !applies(job) { return true; }
    let Some(a) = account(job) else { return true };
    let k = key(job);
    let had = SEEN.lock().unwrap().get(&k).cloned().unwrap_or_default();
    if had.known && now() - had.at < FRESH { return true; }
    let read = tokio::time::timeout(Duration::from_secs(20), atlassian::links(&a, &s(job, "issue_key"))).await;
    let new = match read {
        Ok(Ok(all)) => Links { at: now(), fails: 0, known: true, by: all.into_iter().filter(|l| is_wait(&s(l, "relation"))).collect() },
        // What was known stays; the next try is as soon as the Planner looks again.
        _ => Links { fails: had.fails + 1, ..had.clone() },
    };
    let ok = new.known || new.fails >= TRIES;
    let changed = new.by != had.by;
    SEEN.lock().unwrap().insert(k, new);
    if changed { crate::bus::invalidate("jobs"); }
    ok
}

/// The unfinished tickets this job waits for, as far as Jira's links are known.
pub fn on(job: &Value) -> Vec<Value> {
    if !applies(job) { return vec![]; }
    let by = SEEN.lock().unwrap().get(&key(job)).map(|l| l.by.clone()).unwrap_or_default();
    if by.is_empty() { return by; }
    let site = account(job).map(|a| s(&a, "site_url")).unwrap_or_default();
    by.into_iter().filter(|t| !finished(&site, t) && !builds_on(job, &site, t)).collect()
}

/// Every ticket that Jira says comes before this one, finished or not. Read now if it isn't known (you started it yourself).
pub async fn blockers(job: &Value) -> Vec<Value> {
    if let Some(l) = SEEN.lock().unwrap().get(&key(job)).filter(|l| l.known) { return l.by.clone(); }
    let Some(a) = account(job) else { return vec![] };
    match tokio::time::timeout(Duration::from_secs(20), atlassian::links(&a, &s(job, "issue_key"))).await {
        Ok(Ok(all)) => all.into_iter().filter(|l| is_wait(&s(l, "relation"))).collect(),
        _ => { crate::bus::log("warn", format!("{}: its links in Jira couldn't be read, so it starts without a handover", s(job, "issue_key"))); vec![] }
    }
}

const SAME: &str = "pipeline_id IN (SELECT p.id FROM pipelines p JOIN atlassian_accounts a ON a.id = p.atlassian_account_id WHERE a.site_url = ?1) AND issue_key = ?2";

/// Finished: its pull requests are merged; without any, it is done in Jira.
fn finished(site: &str, ticket: &Value) -> bool {
    let k = s(ticket, "key");
    if db::get(&format!("SELECT 1 AS n FROM jobs WHERE {SAME} AND type = 'jira_issue' AND status IN ('running','review')"), &[&site, &k]).is_some() { return false; }
    let prs: Vec<String> = db::all(&format!("SELECT state FROM ticket_prs WHERE {SAME}"), &[&site, &k]).iter().map(|r| s(r, "state")).collect();
    if prs.iter().any(|x| x == "open") { return false; }
    prs.iter().any(|x| x == "merged") || b(ticket, "done")
}

/// You chose the other ticket's branch to start from, so its work is there already.
fn builds_on(job: &Value, site: &str, ticket: &Value) -> bool {
    os(job, "base_branch").is_some_and(|base| db::get(&format!("SELECT 1 AS n FROM work_items WHERE {SAME} AND branch = ?3"), &[&site, &s(ticket, "key"), &base]).is_some())
}

/// Keeps the links of everything that waits up to date, so that the Planner shows them before a ticket's turn comes.
pub async fn worker() {
    loop {
        tokio::time::sleep(Duration::from_secs(20)).await;
        for j in db::all("SELECT j.* FROM jobs j JOIN pipelines p ON p.id = j.pipeline_id WHERE p.enabled = 1 AND j.type = 'jira_issue' AND j.status IN ('queued','pending_approval') ORDER BY j.position LIMIT 60", &[]) { look(&j).await; }
        planner::kick();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_links_that_make_it_wait() {
        for r in ["is blocked by", "Is Blocked By", "depends on"] { assert!(super::is_wait(r), "{r}"); }
        for r in ["blocks", "relates to", "is cloned by", "is depended on by", "duplicates", ""] { assert!(!super::is_wait(r), "{r}"); }
    }
}
