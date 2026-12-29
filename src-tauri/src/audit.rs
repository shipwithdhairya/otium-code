//! Who did what: every change made outside this PC (pushes, pull requests, Jira and Confluence), approvals, changes to
//! accounts, projects and settings, and commands that were blocked. Kept on this PC; never holds a token or a message's text.
use crate::{bus, db};
use crate::util::*;
use serde_json::{json, Value};

/// `actor`: You, Agent or App (what it does by itself).
pub fn add(actor: &str, action: &str, target: &str, detail: &str) {
    db::run("INSERT INTO audit(at, actor, action, target, detail) VALUES(?1,?2,?3,?4,?5)", &[&now(), &actor, &action, &truncate(target, 300), &truncate(detail, 600)]);
    bus::invalidate("audit");
}

/// The window's own requests that are worth keeping, in words. Only names and ids are taken from them.
pub fn request(method: &str, seg: &[&str], body: &Value) {
    let named = |table: &str, id: &str| db::get(&format!("SELECT label FROM {table} WHERE id = ?1"), &[&id]).map(|r| s(&r, "label")).unwrap_or(id.to_string());
    let keys = || body.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>().join(", ")).unwrap_or_default();
    let kinds = [("ai-accounts", "AI account", "ai_accounts"), ("atlassian", "Atlassian account", "atlassian_accounts"), ("git-accounts", "git account", "git_accounts"), ("cloud-accounts", "cloud account", "cloud_accounts"), ("repos", "repository", "repos"), ("pipelines", "project", "pipelines")];
    match (method, seg) {
        ("PUT", ["settings"]) => { let k = keys(); if k != "theme" { add("You", "Changed settings", &k, "") } }
        ("POST", ["tickets", _, issue, "approve"]) => add("You", "Approved changes for pushing", issue, ""),
        ("POST", ["tickets", _, issue, "feedback"]) => add("You", "Sent review comments to the agent", issue, ""),
        ("POST", ["jobs", id, act]) if ["approve", "cancel", "retry", "skip"].contains(act) => { let j = db::get("SELECT title FROM jobs WHERE id = ?1", &[id]).unwrap_or(Value::Null); add("You", &format!("Job: {act}"), &s(&j, "title"), "") }
        ("POST", ["comments", "undo"]) => add("You", "Took back a decision on a comment", "", ""),
        ("POST", ["comments", id, what]) => { let c = db::get("SELECT issue_key FROM inbox WHERE id = ?1", &[id]).unwrap_or(Value::Null); add("You", if *what == "work" { "Started work on a comment" } else { "Comment needs no action" }, &s(&c, "issue_key"), "") }
        ("POST", ["jobs", "manual"]) => add("You", "Added a ticket to the planner", &s(body, "issue_key"), ""),
        ("POST", ["atlassian", _, "jira", "issue", key, "comment"]) => add("You", "Commented in Jira", key, ""),
        ("POST" | "PUT" | "DELETE", [k, rest @ ..]) if rest.len() < 2 => if let Some((_, word, table)) = kinds.iter().find(|x| x.0 == *k) {
            match (method, rest) {
                ("POST", []) => add("You", &format!("Added {word}"), &s(body, "label"), ""),
                ("PUT", [id]) => { let extra = if *k == "pipelines" { ["permission_mode", "review_first", "auto_start", "atl_write", "enabled"].iter().filter(|f| has(body, f)).map(|f| format!("{f} = {}", match &body[*f] { Value::String(x) => x.clone(), x => x.to_string() })).collect::<Vec<_>>().join(", ") } else { String::new() };
                    add("You", &format!("Changed {word}"), &named(table, id), &format!("{}{}{extra}", keys(), if extra.is_empty() { "" } else { " · " })) }
                ("DELETE", [id]) => add("You", &format!("Removed {word}"), id, ""),
                _ => {}
            }
        },
        _ => {}
    }
}

pub fn list(q: &Value) -> Value {
    let (page, size) = (i(q, "page").max(0), oi(q, "size").unwrap_or(50).clamp(1, 200));
    let like = format!("%{}%", s(q, "q").replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
    let actor = s(q, "actor");
    let cond = "(action LIKE ?1 ESCAPE '\\' OR target LIKE ?1 ESCAPE '\\' OR detail LIKE ?1 ESCAPE '\\') AND (?2 = '' OR actor = ?2)";
    let n = db::get(&format!("SELECT COUNT(*) AS n FROM audit WHERE {cond}"), &[&like, &actor]).map(|r| i(&r, "n")).unwrap_or(0);
    json!({ "total": n, "rows": db::all(&format!("SELECT * FROM audit WHERE {cond} ORDER BY id DESC LIMIT ?3 OFFSET ?4"), &[&like, &actor, &size, &(page * size)]) })
}

/// One field of a CSV file. A leading = + - @ would be run as a formula by a spreadsheet, so it gets a ' in front.
fn csv(x: &str) -> String {
    let x = if x.starts_with(['=', '+', '-', '@', '\t', '\r']) { format!("'{x}") } else { x.to_string() };
    format!("\"{}\"", x.replace('"', "\"\""))
}
pub fn export(path: &str) -> R<Value> {
    let rows = db::all("SELECT * FROM audit ORDER BY id", &[]);
    let mut t = String::from("\u{feff}Time,Who,What,On,Detail\r\n");
    for r in &rows {
        let at = chrono::DateTime::from_timestamp_millis(i(r, "at")).map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S").to_string()).unwrap_or_default();
        t += &format!("{},{},{},{},{}\r\n", csv(&at), csv(&s(r, "actor")), csv(&s(r, "action")), csv(&s(r, "target")), csv(&s(r, "detail")));
    }
    std::fs::write(path, t)?;
    Ok(json!({ "rows": rows.len(), "path": path }))
}

#[cfg(test)]
mod tests {
    #[test]
    fn csv_is_safe_for_spreadsheets() { assert_eq!(super::csv("=1+1"), "\"'=1+1\""); assert_eq!(super::csv("a \"b\""), "\"a \"\"b\"\"\""); }
}
