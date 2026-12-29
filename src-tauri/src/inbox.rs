//! New Jira and pull request comments wait here until the user has read them and says whether they need work.
//! Nothing reaches the Planner, or an agent, before that.
use crate::{bus, db, planner, util::*};
use serde_json::{json, Value};

/// How long "Go Back" can still take a decision back before its work starts.
const GRACE: i64 = 8_000;
/// How long a ticket's work waits for a decision on its other comments, so that one review becomes one job.
const HOLD: i64 = 120_000;

pub struct New<'a> { pub pipeline_id: &'a str, pub issue_key: &'a str, pub kind: &'a str, pub repo_id: Option<&'a str>, pub title: Option<String>, pub url: Option<String>, pub priority: Option<String>, pub payload: Value }

/// Text without characters nobody can see. The agent gets what is stored here, so it must be what the user read.
fn visible(t: &str) -> String {
    let unseen = |c: char| matches!(c as u32, 0x00AD | 0x034F | 0x061C | 0x115F | 0x1160 | 0x17B4 | 0x17B5 | 0x180B..=0x180F | 0x200B | 0x200E | 0x200F | 0x202A..=0x202E | 0x2060..=0x206F | 0x2800 | 0x3164
        | 0xFE00..=0xFE0F | 0xFEFF | 0xFFA0 | 0xFFF0..=0xFFFB | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A | 0xE0000..=0xE0FFF) || (c.is_control() && !matches!(c, '\n' | '\r' | '\t'));
    let kept: Vec<char> = t.chars().filter(|c| !unseen(*c)).collect();
    // Joiners belong inside some emoji and scripts: one at a time, between two characters that aren't plain Latin.
    let joiner = |c: char| matches!(c, '\u{200C}' | '\u{200D}');
    let side = |n: Option<usize>| n.and_then(|n| kept.get(n)).is_some_and(|c| !c.is_ascii() && !c.is_whitespace() && !joiner(*c));
    kept.iter().enumerate().filter(|(n, c)| !joiner(**c) || (side(n.checked_sub(1)) && side(Some(n + 1)))).map(|(_, c)| *c).collect()
}

/// Whether a path written by others only goes down from where it starts: no "..", drive, or \\server, which Windows
/// would sign in to as soon as it is looked at.
fn goes_down(path: &str) -> bool {
    !path.contains(':') && !path.is_empty() && std::path::Path::new(path).components().all(|c| matches!(c, std::path::Component::Normal(_)))
}

/// Keeps one new comment for the user to decide on. `n.payload`: what its job needs besides the comments.
pub fn add(n: &New, comment: &Value) {
    let mut comment = comment.clone();
    for k in ["body", "text", "author", "path"] { if let Some(t) = comment[k].as_str().map(visible) { comment[k] = json!(t); } }
    let comment = &comment;
    // The ticket's title, as its first job knew it.
    let title = n.title.clone().or_else(|| db::get("SELECT title FROM jobs WHERE pipeline_id = ?1 AND issue_key = ?2 AND type = 'jira_issue' ORDER BY created_at DESC LIMIT 1", &[&n.pipeline_id, &n.issue_key])
        .map(|j| s(&j, "title").trim_start_matches(n.issue_key).trim_start_matches(':').trim().to_string()));
    let code = n.repo_id.map(|r| snippet(n.pipeline_id, n.issue_key, r, comment)).unwrap_or(Value::Null);
    db::run("INSERT INTO inbox(id, pipeline_id, issue_key, kind, repo_id, title, url, priority, payload, comment, code, state, created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,'new',?12)",
        &[&uid("cmt_"), &n.pipeline_id, &n.issue_key, &n.kind, &n.repo_id, &title, &n.url, &n.priority, &n.payload.to_string(), &comment.to_string(), &code.to_string(), &now()]);
    bus::invalidate("comments");
}

/// The commented line and the two before it, read from the ticket's own checkout. The path is written by others.
fn snippet(pid: &str, issue: &str, repo_id: &str, c: &Value) -> Value {
    let read = || -> Option<Value> {
        let (path, line) = (os(c, "path")?, oi(c, "line").filter(|l| *l > 0)? as usize);
        if b(c, "old") { return None; } // a removed line: the number belongs to the file as it was
        if !goes_down(&path) { return None; }
        let w = planner::work_item(pid, issue)?;
        let root = planner::ticket_repos(&w).iter().find(|e| s(e, "repo_id") == repo_id).and_then(|e| os(e, "worktree")).or_else(|| os(&w, "worktree"))?;
        let root = std::path::Path::new(&root).canonicalize().ok()?;
        let file = root.join(&path).canonicalize().ok().filter(|f| f.starts_with(&root) && !f.starts_with(root.join(".git")))?;
        if !file.is_file() || file.metadata().ok()?.len() > 1_000_000 { return None; }
        let text = std::fs::read_to_string(file).ok()?;
        let all: Vec<&str> = text.lines().collect();
        if line > all.len() { return None; }
        Some(json!((line.saturating_sub(2).max(1)..=line).map(|n| json!({ "n": n, "t": truncate(all[n - 1], 240), "on": n == line })).collect::<Vec<_>>()))
    };
    read().unwrap_or(Value::Null)
}

fn parsed(r: &Value, k: &str) -> Value { serde_json::from_str(&s(r, k)).unwrap_or(Value::Null) }

/// What waits for a decision, one ticket after the other, oldest first; and whether there is a decision to take back.
/// A ticket keeps its place while you go through its comments.
pub fn list() -> Value {
    let rows = db::all("SELECT i.*, p.label AS project, r.label AS repo, (SELECT MIN(x.rowid) FROM inbox x WHERE (x.state = 'new' OR x.decided_at > ?1) AND x.pipeline_id = i.pipeline_id AND x.issue_key = i.issue_key) AS first
        FROM inbox i JOIN pipelines p ON p.id = i.pipeline_id LEFT JOIN repos r ON r.id = i.repo_id WHERE i.state = 'new' ORDER BY first, i.rowid", &[&(now() - 3_600_000)]);
    let items: Vec<Value> = rows.iter().map(|r| {
        let (c, p) = (parsed(r, "comment"), parsed(r, "payload"));
        json!({ "id": r["id"], "issue_key": r["issue_key"], "title": r["title"], "project": r["project"], "kind": r["kind"], "url": r["url"], "repo": r["repo"], "pr_id": p["pr_id"], "outside": b(&p, "outside"),
            "author": c["author"], "created": c["created"], "text": os(&c, "body").or_else(|| os(&c, "text")).unwrap_or_default(), "path": c["path"], "line": c["line"], "code": parsed(r, "code") })
    }).collect();
    json!({ "items": items, "back": last().is_some() })
}
pub fn count() -> i64 { db::get("SELECT COUNT(*) AS n FROM inbox i JOIN pipelines p ON p.id = i.pipeline_id WHERE i.state = 'new'", &[]).map(|r| i(&r, "n")).unwrap_or(0) }

fn left(pid: &str, issue: &str) -> i64 { db::get("SELECT COUNT(*) AS n FROM inbox WHERE state = 'new' AND pipeline_id = ?1 AND issue_key = ?2", &[&pid, &issue]).map(|r| i(&r, "n")).unwrap_or(0) }

pub fn decide(id: &str, what: &str) -> R<()> {
    let state = match what { "work" => "work", "none" => "none", _ => anyhow::bail!("Unknown decision") };
    let r = db::get("SELECT * FROM inbox WHERE id = ?1", &[&id]).ok_or_else(|| anyhow::anyhow!("Comment not found"))?;
    // A second press changes nothing.
    if db::run("UPDATE inbox SET state = ?1, decided_at = ?2 WHERE id = ?3 AND state = 'new'", &[&state, &now(), &id]).0 == 0 { return Ok(()); }
    let (pid, issue, kind) = (s(&r, "pipeline_id"), s(&r, "issue_key"), s(&r, "kind"));
    if state == "work" {
        let mut payload = parsed(&r, "payload");
        let mut c = parsed(&r, "comment");
        c["inbox"] = json!(id);
        payload["comments"] = json!([c]);
        let repo = os(&payload, "repo").map(|x| format!(" ({x})")).unwrap_or_default();
        let job = planner::enqueue(planner::NewJob { pipeline_id: pid.clone(), kind: kind.clone(), source_key: format!("{issue}#{id}"), issue_key: issue.clone(),
            title: format!("{issue}: 1 {} comment{repo}", if kind == "pr_comment" { "PR" } else { "new" }), url: os(&r, "url"), payload, manual: true, priority: os(&r, "priority") });
        match job {
            Ok(j) => { db::run("UPDATE inbox SET job_id = ?1 WHERE id = ?2", &[&s(&j, "id"), &id]); }
            Err(e) => { db::run("UPDATE inbox SET state = 'new', decided_at = NULL WHERE id = ?1", &[&id]); return Err(e); }
        }
    }
    // The last comment of a pull request was read here, so it isn't unread there either.
    if let Some(repo) = os(&r, "repo_id") {
        if db::get("SELECT 1 AS x FROM inbox WHERE state = 'new' AND pipeline_id = ?1 AND issue_key = ?2 AND repo_id = ?3", &[&pid, &issue, &repo]).is_none() { crate::prs::mark_read(Some(crate::prs::key(&format!("{pid}:{issue}"), &repo))); }
    }
    bus::invalidate("comments");
    planner::kick();
    Ok(())
}

/// The latest decision that can still be taken back: any No Action, or work that hasn't started.
fn last() -> Option<Value> {
    db::get("SELECT i.* FROM inbox i JOIN pipelines p ON p.id = i.pipeline_id LEFT JOIN jobs j ON j.id = i.job_id WHERE i.decided_at > ?1 AND (i.state = 'none' OR (i.state = 'work' AND j.status IN ('queued','pending_approval')))
        ORDER BY i.decided_at DESC, i.rowid DESC LIMIT 1", &[&(now() - 7 * 86_400_000)])
}

/// Takes the latest decision back; returns the comment it was about.
pub fn undo() -> R<Value> {
    let r = last().ok_or_else(|| anyhow::anyhow!("There is nothing to take back"))?;
    let id = s(&r, "id");
    if let Some(job) = os(&r, "job_id").and_then(|j| planner::get(&j)) { planner::drop_comment(&job, &id)?; }
    db::run("UPDATE inbox SET state = 'new', decided_at = NULL, job_id = NULL WHERE id = ?1", &[&id]);
    bus::invalidate("comments");
    Ok(json!({ "id": id }))
}

/// Why a job made of comments shouldn't start yet: it was only just decided on, or more comments of its ticket wait.
pub fn hold(job: &Value) -> Option<&'static str> {
    let at = db::get("SELECT MAX(decided_at) AS at FROM inbox WHERE job_id = ?1", &[&s(job, "id")]).and_then(|r| oi(&r, "at"))?;
    let age = now() - at;
    if age < GRACE { return Some("Starting in a moment"); }
    (age < HOLD && left(&s(job, "pipeline_id"), &s(job, "issue_key")) > 0).then_some("Waiting a moment for your decision on this ticket's other comments")
}

/// The pull request was merged or declined: its comments need no decision any more.
pub fn close(pid: &str, issue: &str, repo_id: &str) {
    if db::run("UPDATE inbox SET state = 'closed' WHERE state = 'new' AND pipeline_id = ?1 AND issue_key = ?2 AND repo_id = ?3", &[&pid, &issue, &repo_id]).0 > 0 { bus::invalidate("comments"); }
}

/// One entry for each ticket with comments to decide on, for the Results page.
pub fn needs() -> Vec<Value> {
    db::all("SELECT i.pipeline_id, i.issue_key, MAX(i.title) AS title, COUNT(*) AS n FROM inbox i JOIN pipelines p ON p.id = i.pipeline_id WHERE i.state = 'new' GROUP BY i.pipeline_id, i.issue_key ORDER BY MIN(i.rowid)", &[]).iter()
        .map(|r| { let n = i(r, "n"); json!({ "kind": "comments", "pipeline_id": r["pipeline_id"], "issue_key": r["issue_key"], "title": r["title"], "why": format!("{n} new comment{} to decide on", if n == 1 { "" } else { "s" }) }) }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn comment_paths_stay_in_the_checkout() {
        for p in ["src/a.ts", "a.ts", "src\\a b.ts"] { assert!(goes_down(p), "{p}"); }
        for p in ["", "../a", "src/../../a", "/etc/a", "\\\\host\\share\\a", "//host/share/a", "\\\\?\\UNC\\host\\a", "C:\\a", "C:a", "a.ts:stream"] { assert!(!goes_down(p), "{p}"); }
    }
    #[test]
    fn unseen_characters_are_dropped() {
        // Variation selectors, runs of joiners and blank characters can carry a message too.
        assert_eq!(visible("a\u{FE00}\u{FE0F}\u{FE01}b\u{200D}\u{200C}\u{200D}c\u{2800}d\u{200D}"), "abcd");
        assert_eq!(visible("\u{1F469}\u{200D}\u{200D}\u{200C}\u{1F4BB}"), "\u{1F469}\u{1F4BB}");
        assert_eq!(visible("\u{0645}\u{06CC}\u{200C}\u{062E}"), "\u{0645}\u{06CC}\u{200C}\u{062E}");
        assert_eq!(visible("ok\u{E0041}\u{E0042}\u{200B}\u{202E}\n\tdone \u{1F469}\u{200D}\u{1F4BB} é"), "ok\n\tdone \u{1F469}\u{200D}\u{1F4BB} é");
    }
}
