//! Whether a ticket's work is right: what the agent says about each requirement, the checks it really ran (read from the
//! thread, not from what it claims), its screenshots, and a second opinion from another AI that can only read.
use crate::{accounts, bus, changes, db, pipelines, planner, threads};
use crate::util::*;
use once_cell::sync::Lazy;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

fn work_key(pid: &str, issue: &str) -> String { format!("{pid}:{issue}") }
pub fn save(key: &str, kind: &str, data: &Value) {
    db::run("INSERT INTO evidence(work_key, kind, data, created_at) VALUES(?1,?2,?3,?4)", &[&key, &kind, &data.to_string(), &now()]);
    bus::invalidate("reviews");
}
fn latest(key: &str, kind: &str) -> Option<Value> {
    let r = db::get("SELECT * FROM evidence WHERE work_key = ?1 AND kind = ?2 ORDER BY id DESC LIMIT 1", &[&key, &kind])?;
    let mut v: Value = serde_json::from_str(&s(&r, "data")).ok()?;
    v["at"] = r["created_at"].clone();
    Some(v)
}

/// What the agent is asked to do about it, for its prompt.
pub const ASK: &str = "- Before you finish, call the `record_evidence` tool (agentdeck MCP): list every requirement of the ticket (or every comment you were given), whether it is met, and the file and line that meet it. Be strict: say \"partly\" or \"not_met\" when that is the truth, and \"unverified\" for what you couldn't check. If you changed something a user sees and you can run it here, take screenshots, save them as PNG files in the scratch folder and pass their paths.";

pub fn tool() -> Value {
    json!({ "name": "record_evidence", "description": "Record how this ticket's work meets each of its requirements, for the person who reviews it. Call it once, at the end; a later call replaces the earlier one.",
        "inputSchema": { "type": "object", "properties": {
            "requirements": { "type": "array", "items": { "type": "object", "properties": {
                "text": { "type": "string", "description": "The requirement, in a few words" },
                "status": { "type": "string", "enum": ["met", "partly", "not_met", "unverified"] },
                "where": { "type": "string", "description": "File and line that meet it, e.g. src/pay.ts:42 (with the repository's folder in front when there are several)" },
                "how": { "type": "string", "description": "How you know, e.g. the test that covers it" } }, "required": ["text", "status"] } },
            "screenshots": { "type": "array", "items": { "type": "object", "properties": { "path": { "type": "string" }, "caption": { "type": "string" } }, "required": ["path"] } } }, "required": ["requirements"] },
        "annotations": { "readOnlyHint": false, "destructiveHint": false } })
}

fn picture_type(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(b"\x89PNG") { Some("png") } else if b.starts_with(&[0xff, 0xd8, 0xff]) { Some("jpeg") } else if b.len() > 12 && b.starts_with(b"RIFF") && &b[8..12] == b"WEBP" { Some("webp") } else { None }
}

/// A file inside `root` from a path an AI wrote: plain relative parts only, so no other folder, drive or network share is ever
/// touched, and links can't lead out either.
fn inside(root: &Path, rel: &str) -> Option<PathBuf> {
    let rel = rel.trim().replace('\\', "/");
    if rel.is_empty() || rel.starts_with('/') || rel.contains(':') { return None; }
    if !Path::new(&rel).components().all(|c| matches!(c, std::path::Component::Normal(_) | std::path::Component::CurDir)) { return None; }
    let (root, real) = (root.canonicalize().ok()?, root.join(&rel).canonicalize().ok()?);
    (real.starts_with(&root) && real.is_file()).then_some(real)
}
/// Whether a place named in a report exists in one of the ticket's worktrees: relative, with the repository's folder in
/// front, or written out in full.
fn exists(wts: &[PathBuf], path: &str) -> bool {
    let p = path.replace('\\', "/");
    wts.iter().any(|w| {
        let full = format!("{}/", w.to_string_lossy().replace('\\', "/"));
        let name = w.file_name().map(|n| format!("{}/", n.to_string_lossy())).unwrap_or_default();
        let after = |pre: &str| p.get(..pre.len()).filter(|x| !pre.is_empty() && x.eq_ignore_ascii_case(pre)).and_then(|_| inside(w, &p[pre.len()..]));
        inside(w, &p).or_else(|| after(&full)).or_else(|| after(&name)).is_some()
    })
}

/// The record_evidence tool.
pub fn record(pid: &str, issue: &str, thread: &str, a: &Value) -> R<String> {
    let key = work_key(pid, issue);
    let reqs: Vec<Value> = a["requirements"].as_array().cloned().unwrap_or_default().iter().take(60).filter(|r| !s(r, "text").trim().is_empty())
        .map(|r| json!({ "text": truncate(&s(r, "text"), 400), "status": status(&s(r, "status")), "where": truncate(&s(r, "where"), 300), "how": truncate(&s(r, "how"), 600) })).collect();
    if reqs.is_empty() { anyhow::bail!("List at least one requirement in `requirements`"); }
    // Pictures only from the ticket's own folders and the scratch folder.
    let mut roots: Vec<PathBuf> = vec![db::data_dir().join("scratch").join(thread)];
    if let Ok((_, wts)) = planner::ticket_worktrees(pid, issue) { roots.extend(wts.into_iter().map(|x| x.2)); }
    let roots: Vec<PathBuf> = roots.iter().filter_map(|r| r.canonicalize().ok()).collect();
    let dir = db::data_dir().join("evidence").join(slugify(&key, 80));
    let (mut shots, mut bad) = (vec![], vec![]);
    for sh in a["screenshots"].as_array().cloned().unwrap_or_default().iter().take(8) {
        let p = s(sh, "path");
        let kept: R<Value> = (|| {
            let ch: Vec<char> = p.chars().take(3).collect();
            if !(ch.len() == 3 && ch[0].is_ascii_alphabetic() && ch[1] == ':' && matches!(ch[2], '\\' | '/')) { anyhow::bail!("give the full path, like C:\\folder\\file.png"); }
            let real = Path::new(&p).canonicalize().map_err(|_| anyhow::anyhow!("not found"))?;
            if !roots.iter().any(|r| real.starts_with(r)) { anyhow::bail!("save it in the scratch folder first"); }
            if real.metadata()?.len() > 6_000_000 { anyhow::bail!("larger than 6 MB"); }
            let bytes = std::fs::read(&real)?;
            let ty = picture_type(&bytes).ok_or_else(|| anyhow::anyhow!("not a PNG, JPEG or WebP picture"))?;
            std::fs::create_dir_all(&dir)?;
            let name = format!("{}.{ty}", uid("shot_"));
            std::fs::write(dir.join(&name), bytes)?;
            Ok(json!({ "file": name, "caption": truncate(&s(sh, "caption"), 200) }))
        })();
        match kept { Ok(v) => shots.push(v), Err(e) => bad.push(format!("{p}: {e}")) }
    }
    save(&key, "report", &json!({ "requirements": reqs, "screenshots": shots }));
    Ok(format!("Recorded {} requirement{} and {} screenshot{}.{}", reqs.len(), if reqs.len() == 1 { "" } else { "s" }, shots.len(), if shots.len() == 1 { "" } else { "s" },
        if bad.is_empty() { String::new() } else { format!(" Not kept: {}", bad.join("; ")) }))
}
fn status(x: &str) -> &'static str { match x { "met" => "met", "partly" => "partly", "not_met" => "not_met", _ => "unverified" } }

/// Commands that check code: tests, linters, type checks and builds.
fn is_check(cmd: &str) -> bool {
    static RE: Lazy<regex::Regex> = Lazy::new(|| regex::Regex::new(r"(?i)\b((npm|pnpm|yarn|bun)\s+(run\s+|--\S+\s+\S+\s+)*(\S*(test|lint|typecheck|type-check|build|check)\S*)|vitest|jest|mocha|pytest|unittest|tsc|eslint|ruff|mypy|flake8|phpunit|playwright\s+test|cypress\s+run|cargo\s+(test|clippy|check|build)|dotnet\s+(test|build)|go\s+(test|build|vet)|mvnw?\b.*\b(test|verify|package)|gradlew?\b.*\b(test|build|check)|rspec|make\s+(test|check|lint|build))").unwrap());
    RE.is_match(cmd)
}
/// Whether a pipe or a later command hides how the check itself ended.
fn hides_result(cmd: &str) -> bool { !cmd.contains("pipefail") && (cmd.contains(" | ") || cmd.contains("||") || cmd.contains(';')) }

/// The checks run in a ticket's thread since `since`, with how each ended the last time it ran.
pub fn checks(thread: &str, since: i64) -> Vec<Value> {
    let rows = db::all("SELECT kind, content, created_at FROM messages WHERE thread_id = ?1 AND created_at >= ?2 AND kind IN ('tool_use','tool_result') ORDER BY id", &[&thread, &since]);
    let mut open: std::collections::HashMap<String, String> = Default::default();
    let mut out: Vec<Value> = vec![];
    for r in rows {
        let c: Value = serde_json::from_str(&s(&r, "content")).unwrap_or(Value::Null);
        let id = s(&c, "id");
        if s(&r, "kind") == "tool_use" {
            let cmd = match &c["input"]["command"] { Value::Array(a) => a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(" "), x => x.as_str().unwrap_or("").to_string() };
            if is_check(&cmd) { open.insert(id, cmd); }
        } else if let Some(cmd) = open.remove(&id) {
            let failed = b(&c, "isError");
            let result = if failed { "failed" } else if hides_result(&cmd) { "unclear" } else { "passed" };
            out.retain(|x| s(x, "command") != cmd);
            out.push(json!({ "command": truncate(&cmd, 400), "result": result, "output": tail(s(&c, "output").trim(), 1500), "at": r["created_at"] }));
        }
    }
    out
}

/// Everything known about a ticket's work, for the Review page.
pub fn view(pid: &str, issue: &str) -> Value {
    let key = work_key(pid, issue);
    let w = planner::work_item(pid, issue).unwrap_or(json!({}));
    // Checks since the last job that changed code came in (approving it starts it again, so not since its start).
    let since = db::get("SELECT created_at FROM jobs WHERE pipeline_id = ?1 AND issue_key = ?2 AND started_at IS NOT NULL AND type NOT IN ('merge_update','thread_push') ORDER BY created_at DESC LIMIT 1", &[&pid, &issue]).map(|j| i(&j, "created_at")).unwrap_or(0);
    let mut report = latest(&key, "report");
    if let Some(r) = report.as_mut() {
        let wts: Vec<PathBuf> = planner::ticket_worktrees(pid, issue).map(|x| x.1.into_iter().map(|t| t.2).collect()).unwrap_or_default();
        for q in r["requirements"].as_array_mut().into_iter().flatten() {
            // A place that isn't there is worth knowing about.
            let path = s(q, "where").split(',').next().unwrap_or("").trim().to_string();
            let path = path.rsplit_once(':').filter(|(_, n)| n.chars().next().is_some_and(|c| c.is_ascii_digit())).map(|x| x.0.to_string()).unwrap_or(path);
            if path.is_empty() || path.contains(' ') { continue; }
            q["missing"] = json!(!exists(&wts, &path));
        }
    }
    json!({ "report": report, "check": latest(&key, "check"), "checks": os(&w, "thread_id").map(|t| checks(&t, since)).unwrap_or_default() })
}

/// One kept screenshot as a data address.
pub fn screenshot(pid: &str, issue: &str, file: &str) -> R<Value> {
    if !file.starts_with("shot_") || !file.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.') { anyhow::bail!("Bad file name"); }
    use base64::{engine::general_purpose::STANDARD as B64, Engine};
    let bytes = std::fs::read(db::data_dir().join("evidence").join(slugify(&work_key(pid, issue), 80)).join(file))?;
    let ty = picture_type(&bytes).ok_or_else(|| anyhow::anyhow!("Not a picture"))?;
    Ok(json!({ "src": format!("data:image/{ty};base64,{}", B64.encode(bytes)) }))
}

// ---------- second opinion ----------

/// The account that checks: the chosen one, or (automatic) one of the project's accounts, best one from another provider than
/// the one that did the work. Never an account outside the project: the code would go to someone else's subscription.
fn checker(p: &Value, worked: Option<&str>) -> Option<Value> {
    let want = os(p, "check_ai")?;
    if want == "off" { return None; }
    if want != "auto" { return accounts::get(&want).filter(accounts::is_available); }
    let by = worked.and_then(accounts::get).map(|a| s(&a, "provider")).unwrap_or_default();
    let free: Vec<Value> = pipelines::chain(p).iter().filter_map(|x| accounts::get(x)).filter(accounts::is_available).collect();
    free.iter().find(|a| s(a, "provider") != by).or_else(|| free.iter().find(|a| Some(s(a, "id").as_str()) != worked)).or(free.first()).cloned()
}

/// The JSON object in an answer (in a ```json block, or the outermost braces).
pub fn answer(text: &str) -> Option<Value> {
    let block = text.rfind("```json").and_then(|a| text[a + 7..].find("```").map(|e| &text[a + 7..a + 7 + e]));
    let braces = text.find('{').and_then(|a| text.rfind('}').filter(|e| *e > a).map(|e| &text[a..=e]));
    [block, braces].into_iter().flatten().find_map(|t| serde_json::from_str::<Value>(t.trim()).ok()).filter(|v| v.is_object())
}

pub enum Opinion { Off, Skipped(String), Stopped, Done(Vec<Value>) }

/// Has another AI check the ticket's changes. Its remarks appear on the Review page; the ones that must be fixed are returned.
pub async fn second_opinion(p: &Value, issue: &str, tid: &str, worked: Option<&str>, task: &str) -> Opinion {
    let pid = s(p, "id");
    if os(p, "check_ai").map_or(true, |x| x == "off") { return Opinion::Off; }
    let Some(acc) = checker(p, worked) else { return Opinion::Skipped("no AI account is free to check the work".into()) };
    let view = match changes::diffs(&pid, issue).await { Ok(v) => v, Err(e) => return Opinion::Skipped(e.to_string()) };
    if view.is_empty() { return Opinion::Off; }
    let who = if s(&acc, "provider") == "codex" { "Codex" } else { "Claude" };
    let dir = db::data_dir().join("scratch").join(uid("check-"));
    let text = view.iter().map(|(r, wt, d)| format!("===== repository {} — folder {} =====\n{d}", s(r, "label"), wt.display())).collect::<Vec<_>>().join("\n\n");
    if let Err(e) = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(dir.join("changes.diff"), &text)) { return Opinion::Skipped(e.to_string()); }
    let cwd = view[0].1.clone();
    let prompt = format!("You are checking another developer's work before it goes to code review. You can read files but not change anything.

What was asked for:
{task}

The changes are in {} (a diff per repository; the full files are in the folders named there). Read the diff, then the code around it.

Check, in this order: is every requirement met; does the change work in the cases that matter (errors, empty and odd input, existing callers); does it break or weaken anything (security, data, other features); are the tests real. Report only problems you have confirmed in the code. No style remarks, no praise, no guesses.

Answer with only this JSON in a ```json block:
{{\"verdict\": \"good\" or \"needs_work\", \"summary\": \"one or two sentences\", \"requirements\": [{{\"text\": \"…\", \"status\": \"met|partly|not_met|unverified\", \"where\": \"file:line\"}}], \"findings\": [{{\"repo\": \"repository name\", \"path\": \"file as in the diff\", \"line\": line number in the new file or null, \"severity\": \"must_fix\" or \"consider\", \"body\": \"what is wrong, when it happens, and how to fix it\"}}]}}
Use \"must_fix\" only for an unmet requirement, a bug, a security problem or lost data.", dir.join("changes.diff").display());
    threads::add_message(tid, "system", "info", json!({ "text": format!("{who} ({}) is checking the changes", s(&acc, "label")) }), None);
    let extra: Vec<PathBuf> = view.iter().skip(1).map(|x| x.1.clone()).chain([dir.clone()]).collect();
    let res = threads::read_only(tid, &acc, &cwd.to_string_lossy(), prompt, extra).await;
    let _ = std::fs::remove_dir_all(&dir); // made above
    if res.cancelled { return Opinion::Stopped; }
    if !res.ok {
        if res.rate_limited { accounts::set_limited(&s(&acc, "id"), res.reset_at); }
        return Opinion::Skipped(clip(&res.error.unwrap_or("it ended early".into()), 300));
    }
    let Some(v) = answer(&res.final_text.unwrap_or_default()) else { return Opinion::Skipped(format!("{who}'s answer couldn't be read")) };
    let key = work_key(&pid, issue);
    // Remarks from an earlier check are about earlier code.
    db::run("UPDATE review_comments SET state = 'dismissed' WHERE work_key = ?1 AND author != 'you' AND state IN ('note','draft')", &[&key]);
    let mut must = vec![];
    let found = v["findings"].as_array().cloned().unwrap_or_default();
    for f in found.iter().take(40).filter(|f| !s(f, "body").trim().is_empty()) {
        let name = s(f, "repo").to_lowercase();
        let r = view.iter().find(|x| s(&x.0, "label").to_lowercase() == name || s(&x.0, "slug").to_lowercase() == name).unwrap_or(&view[0]);
        let line = oi(f, "line").filter(|l| *l > 0);
        let path = os(f, "path").map(|x| x.replace('\\', "/")).filter(|x| inside(&r.1, x).is_some());
        let code = path.as_ref().zip(line).and_then(|(x, l)| std::fs::read_to_string(inside(&r.1, x)?).ok()?.lines().nth(l as usize - 1).map(|t| t.to_string()));
        let hard = s(f, "severity") == "must_fix";
        let id = uid("rc_");
        db::run("INSERT INTO review_comments(id, work_key, repo_id, path, side, line, code, body, author, state, created_at, severity) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,'note',?10,?11)",
            &[&id, &key, &s(&r.0, "id"), &path, &if line.is_some() { "new" } else { "" }, &line, &code.map(|c| truncate(&c, 400)), &truncate(&s(f, "body"), 4000), &who, &now(), &if hard { "must_fix" } else { "consider" }]);
        if hard { must.push(json!({ "id": id, "repo": s(&r.0, "label"), "path": path, "line": line, "side": "new", "body": truncate(&s(f, "body"), 4000) })); }
    }
    let reqs: Vec<Value> = v["requirements"].as_array().cloned().unwrap_or_default().iter().take(60).map(|r| json!({ "text": truncate(&s(r, "text"), 400), "status": status(&s(r, "status")), "where": truncate(&s(r, "where"), 300) })).collect();
    save(&key, "check", &json!({ "by": who, "account": acc["label"], "same": Some(s(&acc, "id").as_str()) == worked, "verdict": if must.is_empty() && s(&v, "verdict") != "needs_work" { "good" } else { "needs_work" },
        "summary": truncate(&s(&v, "summary"), 1000), "requirements": reqs, "must_fix": must.len(), "findings": found.len(), "fixed": false }));
    threads::add_message(tid, "assistant", "text", json!({ "text": format!("**{who}'s check:** {}{}", s(&v, "summary"),
        if found.is_empty() { String::new() } else { format!("\n\n{}", found.iter().map(|f| format!("- {}{}: {}", if s(f, "severity") == "must_fix" { "**Must fix** " } else { "" }, os(f, "path").unwrap_or("Whole change".into()), s(f, "body"))).collect::<Vec<_>>().join("\n")) }), "check": true }), Some(&s(&acc, "id")));
    Opinion::Done(must)
}

/// The agent was asked to fix these remarks of the check.
pub fn sent(pid: &str, issue: &str, must: &[Value]) {
    for m in must { db::run("UPDATE review_comments SET state = 'sent' WHERE id = ?1", &[&s(m, "id")]); }
    let key = work_key(pid, issue);
    if let Some(mut c) = latest(&key, "check") { c["fixed"] = json!(true); save(&key, "check", &c); }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn finds_checks_and_hidden_results() {
        for c in ["npm test", "npm run test:unit -- a", "cd web && npx vitest run", "pnpm run typecheck", "cargo test --lib", "python -m pytest -q", "dotnet test", "npx tsc --noEmit", "./gradlew test", "yarn build"] { assert!(is_check(c), "{c}"); }
        for c in ["ls", "cat test.txt", "git status", "npm install", "grep -rn build src", "node server.js"] { assert!(!is_check(c), "{c}"); }
        assert!(hides_result("npm test | tail -5") && hides_result("npm test || true") && hides_result("npm test; echo done"));
        assert!(!hides_result("cd a && npm test 2>&1") && !hides_result("set -o pipefail; npm test | tail"));
    }
    #[test]
    fn reads_the_answer() {
        assert_eq!(answer("Here:\n```json\n{\"verdict\": \"good\"}\n```\nDone").unwrap()["verdict"], "good");
        assert_eq!(answer("{\"a\": {\"b\": 1}}").unwrap()["a"]["b"], 1);
        assert!(answer("no json").is_none() && answer("```json\n[1]\n```").is_none());
    }
    #[test]
    fn only_files_of_the_ticket() {
        let d = std::env::temp_dir().join(uid("agentdeck-test-")).join("api");
        std::fs::create_dir_all(d.join("src")).unwrap();
        std::fs::write(d.join("src/a.ts"), "x").unwrap();
        std::fs::write(d.parent().unwrap().join("out.txt"), "x").unwrap();
        let w = [d.clone()];
        for p in ["src/a.ts", "src\\a.ts", "./src/a.ts", "api/src/a.ts", &d.join("src/a.ts").to_string_lossy()] { assert!(exists(&w, p), "{p}"); }
        for p in ["../out.txt", "src/../../out.txt", "/src/a.ts", "\\\\server\\share\\a", "//server/share/a", "C:src/a.ts", "C:/Windows/win.ini", "src/b.ts", ""] { assert!(!exists(&w, p), "{p}"); }
        std::fs::remove_dir_all(d.parent().unwrap()).unwrap();
    }
    #[test]
    fn knows_pictures() { assert_eq!(picture_type(b"\x89PNG\r\n"), Some("png")); assert_eq!(picture_type(b"MZ..."), None); }
}
