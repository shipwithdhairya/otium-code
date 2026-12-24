//! Moves a ticket to "In Review" in Jira once its code is pushed and nobody still owes a decision on it.
//! The agent says whether a decision is open: in the last line of its summary, or when it calls push_ticket.
use crate::util::*;
use crate::{atlassian, bus, db, pipelines, planner, threads};
use serde_json::{json, Value};

/// The status a pushed ticket moves to, unless the project names another.
const STATUS: &str = "In Review";

/// What counts as a pending decision, for the agent.
pub const RULE: &str = "A pending decision is an open question about this ticket that a person (the user, the reporter, a reviewer, anyone) must still answer and that could change the work, whether you raise it or the ticket or its comments already did and nobody answered. Waiting for the normal PR review, merge, deployment or testing is not one, and neither is a choice you already made and only mention.";

/// Asks for the line that `split` reads.
pub fn ask() -> String {
    format!("- {RULE} End your final message with one line on its own: `Pending decision: none`, or `Pending decision: <who must decide what>`. This line is removed from the PR description, so also explain an open question in the summary.")
}

#[derive(Debug, PartialEq)]
pub enum Pending { Unknown, None, Some(String) }

impl Pending {
    /// As text that `parse` turns back into the same thing.
    pub fn text(&self) -> String { match self { Pending::Unknown => String::new(), Pending::None => "none".into(), Pending::Some(x) => x.clone() } }
}

pub fn parse(answer: &str) -> Pending {
    let t = answer.trim().trim_matches(|c: char| "*_`.<>\"' ".contains(c)).trim();
    match t.to_lowercase().as_str() { "" => Pending::Unknown, "none" | "no" | "nothing" | "n/a" | "nobody" | "no one" => Pending::None, _ => Pending::Some(t.to_string()) }
}

/// The agent's summary without its "Pending decision:" line, and what that line said.
pub fn split(text: &str) -> (String, Pending) {
    static LINE: once_cell::sync::Lazy<regex::Regex> = once_cell::sync::Lazy::new(|| regex::Regex::new(r"(?i)^[\s>*_`#-]*pending decisions?[*_`]*\s*:(.*)$").unwrap());
    let mut found = Pending::Unknown;
    let kept: Vec<&str> = text.lines().filter(|l| match LINE.captures(l) { Some(m) => { found = parse(&m[1]); false } None => true }).collect();
    if found == Pending::Unknown { return (text.to_string(), found); }
    (kept.join("\n").trim_end().to_string(), found)
}

/// Moves the issue to In Review. None when it is there already, or done (a finished ticket is never reopened).
async fn move_issue(a: &Value, key: &str, to: &str) -> R<Option<String>> {
    let path = format!("/rest/api/3/issue/{}", urlencoding::encode(key));
    let status = atlassian::req(a, "GET", &format!("{path}?fields=status"), None).await?["fields"]["status"].clone();
    if s(&status, "name").eq_ignore_ascii_case(to) || s(&status["statusCategory"], "key") == "done" { return Ok(None); }
    let all = atlassian::req(a, "GET", &format!("{path}/transitions"), None).await?["transitions"].as_array().cloned().unwrap_or_default();
    let t = all.iter().find(|t| s(&t["to"], "name").eq_ignore_ascii_case(to))
        .ok_or_else(|| anyhow::anyhow!("its workflow has no move from \"{}\" to \"{to}\"", s(&status, "name")))?;
    atlassian::req(a, "POST", &format!("{path}/transitions"), Some(json!({ "transition": { "id": t["id"] } }))).await?;
    crate::audit::add("App", "Changed Jira status", key, &format!("{} → {to}", s(&status, "name")));
    Ok(Some(s(&status, "name")))
}

/// After work on a ticket. `pushed`: code was pushed now, in every repo that had some. Without a push, the ticket moves
/// only if an earlier push was held back by a decision that is now settled and its PR is still open.
/// Returns a line for the thread, or None when there is nothing to tell. Never fails the push itself.
pub async fn after_work(pid: &str, issue: &str, pending: Pending, pushed: bool) -> Option<String> {
    let mut parts = issue.splitn(2, '-'); // only Jira tickets; a Confluence task has no status to move
    let project = parts.next().unwrap_or("");
    if !project.starts_with(|c: char| c.is_ascii_alphabetic()) || !parts.next().is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())) { return None; }
    let p = pipelines::get(pid)?;
    let a = os(&p, "atlassian_account_id").and_then(|id| atlassian::get(&id))?;
    let to = os(&p, "review_status").map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).unwrap_or(STATUS.into());
    if to.eq_ignore_ascii_case("none") { return None; }
    let w = planner::work_item(pid, issue)?;
    let held = os(&w, "held_for").filter(|x| !x.is_empty());
    let hold = |why: &str| db::run("UPDATE work_items SET held_for = ?1 WHERE key = ?2", &[&why, &s(&w, "key")]);
    match pending {
        Pending::Some(what) => {
            if !pushed && held.is_none() { return None; }
            hold(&what);
            Some(format!("Jira status left as it is. Pending decision: {what}"))
        }
        Pending::Unknown => pushed.then(|| {
            let why = held.map(|h| format!("a decision was still pending: {h}")).unwrap_or_else(|| "the agent didn't say whether a decision is pending".into());
            bus::log("info", format!("{issue}: Jira status left as it is ({why})"));
            format!("Jira status left as it is: {why}")
        }),
        Pending::None => {
            let open = planner::ticket_repos(&w).iter().any(|e| os(e, "pr_url").is_some() && os(e, "pr_state").map_or(true, |x| x == "open"));
            if !pushed && !(held.is_some() && open) { return None; }
            match move_issue(&a, issue, &to).await {
                Ok(from) => {
                    hold("");
                    let from = from?;
                    bus::log("info", format!("{issue}: moved from {from} to {to} in Jira"));
                    Some(format!("Moved {issue} from {from} to {to} in Jira"))
                }
                Err(e) => {
                    bus::log("warn", format!("{issue}: could not move to {to} in Jira: {e}"));
                    Some(format!("Could not move {issue} to {to} in Jira: {e}"))
                }
            }
        }
    }
}

/// after_work for a planner job: the outcome is shown in the ticket's thread.
pub async fn after_job(tid: &str, pid: &str, issue: &str, pending: Pending, pushed: bool) {
    if let Some(t) = after_work(pid, issue, pending, pushed).await { threads::add_message(tid, "system", "info", json!({ "text": t }), None); }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_and_removes_the_line() {
        assert_eq!(split("Did it.\n\nPending decision: none"), ("Did it.".into(), Pending::None));
        assert_eq!(split("Did it.\n**Pending decision:** None."), ("Did it.".into(), Pending::None));
        assert_eq!(split("A\n- `Pending decision: Maya: keep the 2.5% cap?`\n"), ("A".into(), Pending::Some("Maya: keep the 2.5% cap?".into())));
        assert_eq!(split("Pending decision: none of the options was chosen by Maya").1, Pending::Some("none of the options was chosen by Maya".into()));
        assert_eq!(split("No line; the pending decision is his"), ("No line; the pending decision is his".into(), Pending::Unknown));
    }
}
