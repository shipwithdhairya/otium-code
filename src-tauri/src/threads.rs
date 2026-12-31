//! Chat threads. Each turn runs headlessly on one AI account; when that account is out of usage
//! the turn moves to the next account in the chain.
use crate::accounts;
use crate::bus;
use crate::cloud;
use crate::db::{self, get_setting};
use crate::runner::{self, Cancel, Ev, RunOpts, RunResult};
use crate::util::*;
use once_cell::sync::Lazy;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

static RUNNING: Lazy<Mutex<HashMap<String, Arc<Cancel>>>> = Lazy::new(|| Mutex::new(HashMap::new()));

pub fn list() -> Vec<Value> { db::all("SELECT * FROM threads ORDER BY updated_at DESC", &[]) }
pub fn get(id: &str) -> Option<Value> { db::get("SELECT * FROM threads WHERE id = ?1", &[&id]) }

pub fn messages(thread_id: &str) -> Vec<Value> {
    db::all("SELECT * FROM messages WHERE thread_id = ?1 ORDER BY id", &[&thread_id]).into_iter().map(|mut m| {
        let c: Value = serde_json::from_str(&s(&m, "content")).unwrap_or(Value::Null);
        m["content"] = c;
        m
    }).collect()
}

fn emit_thread(id: &str) {
    if let Some(t) = get(id) { bus::emit(json!({ "type": "thread", "thread": t })); }
    bus::invalidate("threads");
}

pub fn create(i: &Value) -> Value {
    let id = uid("th_");
    let t = now();
    // A thread opened from a ticket inherits its project's setup: folder, cloud accounts, permission mode, AI account and
    // default model and effort. The thread can change its model later (chip or /model); that choice then sticks to the thread.
    let rule = os(i, "pipeline_id").and_then(|p| crate::pipelines::get(&p));
    let repo = rule.as_ref().and_then(|r| os(r, "repo_id")).and_then(|r| crate::git::get_repo(&r));
    let mode = os(i, "permission_mode").or(rule.as_ref().map(|r| s(r, "permission_mode"))).unwrap_or_default();
    let perm = match mode.as_str() { "full" => "full", "auto" => "auto", _ => "edits" };
    let cwd = os(i, "cwd").or(repo.as_ref().and_then(|r| os(r, "local_path"))).or_else(|| Some(get_setting("default_cwd", "")).filter(|x| !x.is_empty()));
    let cloud = if i["cloud_ids"].is_array() { i["cloud_ids"].to_string() } else { repo.as_ref().map(|r| s(r, "cloud_ids")).filter(|c| !c.is_empty()).unwrap_or("[]".into()) };
    let acc = os(i, "ai_account_id").or_else(|| rule.as_ref().and_then(|r| first_available(&crate::pipelines::chain(r)).map(|a| s(&a, "id"))));
    let model = os(i, "model").or_else(|| rule.as_ref().and_then(|r| os(r, "model")));
    let effort = os(i, "effort").or_else(|| rule.as_ref().and_then(|r| os(r, "effort")));
    db::run("INSERT INTO threads(id, title, ai_account_id, cwd, permission_mode, job_id, cloud_ids, created_at, updated_at, model, effort, codex_model) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
        &[&id, &os(i, "title").unwrap_or("New thread".into()), &acc, &cwd, &perm, &os(i, "job_id"), &cloud, &t, &t, &model, &effort, &os(i, "codex_model").or_else(|| rule.as_ref().and_then(|r| os(r, "codex_model")))]);
    bus::invalidate("threads");
    get(&id).unwrap()
}

pub fn update(id: &str, p: &Value) -> R<()> {
    let t = get(id).ok_or_else(|| anyhow::anyhow!("Thread not found"))?;
    let title = os(p, "title").unwrap_or(s(&t, "title"));
    let acc = if has(p, "ai_account_id") { os(p, "ai_account_id") } else { os(&t, "ai_account_id") };
    let cwd = if has(p, "cwd") { os(p, "cwd") } else { os(&t, "cwd") };
    let perm = os(p, "permission_mode").unwrap_or(s(&t, "permission_mode"));
    for k in ["model", "codex_model", "effort"] {
        if has(p, k) { db::run(&format!("UPDATE threads SET {k} = ?1 WHERE id = ?2"), &[&os(p, k).filter(|v| !v.trim().is_empty()), &id]); }
    }
    db::run("UPDATE threads SET title=?1, ai_account_id=?2, cwd=?3, permission_mode=?4, updated_at=?5 WHERE id=?6", &[&title, &acc, &cwd, &perm, &now(), &id]);
    if p["cloud_ids"].is_array() { db::run("UPDATE threads SET cloud_ids = ?1 WHERE id = ?2", &[&p["cloud_ids"].to_string(), &id]); }
    // One started with the old rights, account, folder or clouds doesn't stay.
    if ["permission_mode", "ai_account_id", "cwd", "cloud_ids"].iter().any(|k| has(p, k)) { crate::warm::let_go(id); }
    emit_thread(id);
    Ok(())
}

/// Forget the agent's conversation (like /clear): the next message starts a fresh session. History stays visible.
pub fn clear_session(id: &str) {
    crate::warm::let_go(id);
    db::run("UPDATE threads SET session_id = NULL, session_provider = NULL WHERE id = ?1", &[&id]);
    add_message(id, "system", "info", json!({ "text": "Context cleared. The next message starts a new conversation." }), None);
    emit_thread(id);
}

pub fn delete(id: &str) {
    cancel(id);
    db::run("DELETE FROM messages WHERE thread_id = ?1", &[&id]);
    db::run("DELETE FROM threads WHERE id = ?1", &[&id]);
    bus::invalidate("threads");
}

pub fn add_message(thread_id: &str, role: &str, kind: &str, content: Value, account: Option<&str>) {
    let (_, rowid) = db::run("INSERT INTO messages(thread_id, role, kind, content, ai_account_id, created_at) VALUES(?1,?2,?3,?4,?5,?6)",
        &[&thread_id, &role, &kind, &content.to_string(), &account, &now()]);
    db::run("UPDATE threads SET updated_at = ?1 WHERE id = ?2", &[&now(), &thread_id]);
    if let Some(mut m) = db::get("SELECT * FROM messages WHERE id = ?1", &[&rowid]) {
        m["content"] = content;
        bus::emit(json!({ "type": "message", "threadId": thread_id, "message": m }));
    }
}

/// The agent's push_ticket runs in another process, whose messages are saved but can't reach the window. While it runs,
/// pass them on.
fn show_push_notes(thread_id: &str) {
    let tid = thread_id.to_string();
    let mut last = db::get("SELECT MAX(id) AS m FROM messages", &[]).and_then(|r| r["m"].as_i64()).unwrap_or(0);
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            for mut m in db::all("SELECT * FROM messages WHERE thread_id = ?1 AND id > ?2 ORDER BY id", &[&tid, &last]) {
                last = m["id"].as_i64().unwrap_or(last);
                if s(&m, "kind") == "tool_result" { return; }
                m["content"] = serde_json::from_str(&s(&m, "content")).unwrap_or(Value::Null);
                if b(&m["content"], "pushNote") { bus::emit(json!({ "type": "message", "threadId": tid, "message": m })); }
            }
            if !RUNNING.lock().unwrap().contains_key(&tid) { return; }
        }
    });
}

pub fn cancel(id: &str) {
    db::run("UPDATE threads SET resume_at = NULL, resume_note = NULL WHERE id = ?1", &[&id]); // Stop also cancels any pending auto-resume
    if let Some(c) = RUNNING.lock().unwrap().get(id) { c.cancel(); }
    crate::warm::let_go(id);
}

/// The agent is replying in this thread right now.
pub fn replying(id: &str) -> bool { RUNNING.lock().unwrap().contains_key(id) }
/// Makes `job` the one this thread is working for, so a message sent meanwhile is known to interrupt it.
pub fn set_job(id: &str, job: &str) { db::run("UPDATE threads SET job_id = ?1 WHERE id = ?2", &[&job, &id]); }

pub fn is_running(id: &str) -> bool {
    // A turn in progress, or a planner job still working on this thread (e.g. committing or opening the PR between turns).
    RUNNING.lock().unwrap().contains_key(id)
        || get(id).and_then(|t| os(&t, "job_id")).and_then(|j| crate::planner::get(&j)).map(|j| s(&j, "status") == "running").unwrap_or(false)
}

/// A new message arrived while the agent is working: stop the current turn (and the planner job driving it, so it
/// doesn't go on to commit and open a PR) and wait until it has stopped, so the message can go next with the same session.
pub async fn interrupt(id: &str) {
    if !is_running(id) { return; }
    let job = get(id).and_then(|t| os(&t, "job_id")).and_then(|j| crate::planner::get(&j)).filter(|j| s(j, "status") == "running");
    // The agent has finished and the work is being pushed: answer the message while that goes on.
    if job.as_ref().is_some_and(|j| crate::planner::is_pushing(&s(j, "id"))) && !RUNNING.lock().unwrap().contains_key(id) { return; }
    match &job {
        Some(j) => { let _ = crate::planner::action(&s(j, "id"), "cancel"); }
        None => cancel(id),
    }
    for _ in 0..150 { // up to 30 s
        if !is_running(id) { break; }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    if let Some(j) = job {
        db::run("UPDATE jobs SET error = 'Stopped by your message in the thread. Press Retry to run the job again.' WHERE id = ?1 AND status = 'cancelled'", &[&s(&j, "id")]);
        bus::invalidate("jobs");
    }
    add_message(id, "system", "info", json!({ "text": "Stopped the current turn to read your new message" }), None);
}

/// Text-only replay of the conversation, used when a turn moves to an account that can't resume the old session.
fn transcript(thread_id: &str) -> String {
    let mut lines = vec![];
    for m in messages(thread_id) {
        if s(&m, "kind") != "text" { continue; }
        match s(&m, "role").as_str() {
            "user" => lines.push(format!("USER: {}", s(&m["content"], "text"))),
            "assistant" => lines.push(format!("ASSISTANT: {}", s(&m["content"], "text"))),
            _ => {}
        }
    }
    let t = lines.join("\n\n");
    if t.chars().count() > 12_000 { format!("…{}", tail(&t, 12_000)) } else { t }
}

fn persist(thread_id: &str, acc: &str, e: Ev) {
    let a = Some(acc);
    match e {
        Ev::Text(t) => {
            // The exact model that wrote it (known when a run starts), so older replies keep their own label.
            let model = accounts::get(acc).and_then(|_| get(thread_id)).and_then(|t| os(&t, "active_model"));
            add_message(thread_id, "assistant", "text", json!({ "text": t, "model": model }), a)
        }
        Ev::Thinking(t) => add_message(thread_id, "assistant", "thinking", json!({ "text": t }), a),
        Ev::ToolUse { name, input, id } => {
            let push = name.ends_with("push_ticket");
            add_message(thread_id, "tool", "tool_use", json!({ "name": name, "input": input, "id": id }), a);
            if push { show_push_notes(thread_id); }
        }
        Ev::ToolResult { output, is_error, id } => {
            if is_error && output.contains(crate::guard::SAID) { crate::audit::add("Agent", "Command blocked", &get(thread_id).map(|t| s(&t, "title")).unwrap_or_default(), &output); }
            add_message(thread_id, "tool", "tool_result", json!({ "output": output, "isError": is_error, "id": id }), a)
        }
        Ev::Result { cost, usage, is_error } => add_message(thread_id, "system", "result", json!({ "costUsd": cost, "usage": usage, "isError": is_error }), a),
        Ev::Error(t) => add_message(thread_id, "error", "text", json!({ "text": t }), a),
        Ev::Init { commands, model } => {
            if !commands.is_empty() {
                let list = serde_json::to_string(&commands).unwrap();
                db::run("UPDATE threads SET commands = ?1 WHERE id = ?2", &[&list, &thread_id]);
                db::set_setting("claude_commands", &list); // shown for threads that haven't run yet
            }
            db::run("UPDATE threads SET active_model = ?1 WHERE id = ?2", &[&model, &thread_id]);
            emit_thread(thread_id);
        }
        Ev::Session(sid) => { db::run("UPDATE threads SET session_id = ?1, session_provider = ?2 WHERE id = ?3", &[&sid, &acc, &thread_id]); }
        Ev::Quota(w) => accounts::set_quota(acc, &w),
    }
}

#[derive(Default)]
/// `atlassian_ids`: which Atlassian accounts the agent's Jira/Confluence tools may use (None = all of them).
/// `repo_path`: the main checkout behind a worktree (where its code graph lives).
pub struct SendOpts { pub chain: Vec<String>, pub display_text: Option<String>, pub cloud_ids: Option<Vec<String>>, pub atlassian_ids: Option<Vec<String>>, pub repo_path: Option<String> }

#[derive(Default, Debug)]
pub struct Turn { pub res: RunResult, pub account_id: Option<String>, pub exhausted: bool }

pub async fn send(thread_id: &str, prompt: &str, o: SendOpts) -> R<Turn> {
    let thread = get(thread_id).ok_or_else(|| anyhow::anyhow!("Thread not found"))?;
    if RUNNING.lock().unwrap().contains_key(thread_id) { anyhow::bail!("This thread is already running"); }
    let mut cwd = s(&thread, "cwd");
    if cwd.is_empty() {
        // No folder chosen: use the default from Settings, else the home folder, and remember it on the thread.
        cwd = Some(get_setting("default_cwd", "")).filter(|x| !x.is_empty())
            .or_else(|| dirs::home_dir().map(|h| h.to_string_lossy().to_string())).unwrap_or_default();
        db::run("UPDATE threads SET cwd = ?1 WHERE id = ?2", &[&cwd, &thread_id]);
        bus::invalidate("threads");
    }
    if !std::path::Path::new(&cwd).is_dir() { anyhow::bail!("The folder {cwd} doesn't exist. Choose another folder in the panel on the right."); }

    let mut chain = o.chain.clone();
    if chain.is_empty() {
        chain = chat_chain(&thread);
        if chain.is_empty() { anyhow::bail!("Pick an AI account for this thread first"); }
    }

    let sent = now();
    add_message(thread_id, "user", "text", json!({ "text": o.display_text.clone().unwrap_or_else(|| prompt.to_string()) }), None);
    db::run("UPDATE threads SET status = 'running', updated_at = ?1 WHERE id = ?2", &[&now(), &thread_id]);
    emit_thread(thread_id);

    let cloud_ids = o.cloud_ids.clone().unwrap_or_else(|| ids(&s(&thread, "cloud_ids")));
    let _gone = cloud::Forget(thread_id.to_string());
    let ctx = cloud::context(&cloud_ids, thread_id);
    // A ticket's thread keeps to its project's Atlassian account, in follow-up messages too.
    let atlassian_ids = o.atlassian_ids.clone().or_else(|| crate::planner::ticket_of_thread(thread_id).and_then(|(p, _)| crate::pipelines::get(&p)).map(|p| os(&p, "atlassian_account_id").into_iter().collect()));
    let mcp = crate::mcp::setup(atlassian_ids.as_deref(), thread_id);
    let notes: Vec<&str> = [ctx.note.as_str(), mcp.as_ref().map(|m| m.1.as_str()).unwrap_or("")].into_iter().filter(|n| !n.is_empty()).collect();
    // Code graph (graphify): use the nearest one; build or refresh the repo's in the background.
    let cwd_path = std::path::Path::new(&cwd);
    let repo_path = o.repo_path.as_deref().map(std::path::Path::new);
    let graph_note = crate::graph::find(cwd_path, repo_path).map(|g| crate::graph::note(&g));
    if let Some(ws) = repo_path.and_then(crate::graph::workspace_of) { crate::graph::ensure(&ws); }
    let mut notes = notes;
    if let Some(g) = &graph_note { notes.push(g.as_str()); }
    let scratch = db::data_dir().join("scratch").join(thread_id);
    let _ = std::fs::create_dir_all(&scratch);
    let scratch_note = format!("<scratch>\nFor temporary or throwaway files (experiments, notes, one-off scripts) use {} rather than the repository or ~/.claude.\n</scratch>", scratch.display());
    notes.push(scratch_note.as_str());
    let workspace = crate::planner::ticket_workspace(thread_id);
    if let Some((_, note)) = &workspace { notes.push(note.as_str()); }
    let extra_dirs: Vec<std::path::PathBuf> = workspace.as_ref().map(|w| w.0.clone()).unwrap_or_default();
    // Headless runs end when the reply ends: a background command's "done" notice never arrives, so the agent sits in
    // sleep loops or stops before the result. Keep long commands in the foreground.
    notes.push(crate::planner::NO_BRAND);
    notes.push("<headless>\nThis session runs headless inside Otium Code. Don't start commands in the background (no run_in_background, no trailing &) and don't wait with sleep: run tests and builds in the foreground with a long enough timeout (up to 600000 ms), splitting a long suite into parts if needed.\n</headless>");
    let system_note = if notes.is_empty() { None } else { Some(notes.join("\n\n")) };
    let base_prompt = prompt.to_string();
    let is_command = prompt.trim_start().starts_with('/');
    let same_files = crate::between::note(thread_id);
    let mcp_config = mcp.map(|m| m.0);
    let mut extra_env = ctx.env.clone();
    extra_env.push(("AGENTDECK_NOTICE".into(), Some(crate::between::notice_file(thread_id).to_string_lossy().to_string())));
    if crate::planner::ticket_of_thread(thread_id).and_then(|(p, _)| crate::pipelines::get(&p)).is_some_and(|p| b(&p, "review_first")) {
        // Git itself sends every push nowhere, which also covers Codex, whose commands the check doesn't see.
        for (k, v) in [("AGENTDECK_NO_PUSH", "1"), ("GIT_CONFIG_COUNT", "1"), ("GIT_CONFIG_KEY_0", "url.file:///waits-for-your-review/.pushInsteadOf"), ("GIT_CONFIG_VALUE_0", "")] { extra_env.push((k.into(), Some(v.into()))); }
    }
    db::run("UPDATE threads SET resume_at = NULL, resume_note = NULL WHERE id = ?1", &[&thread_id]);

    if now() - sent > 3000 { bus::log("info", format!("Preparing a message took {:.1} s", (now() - sent) as f64 / 1e3)); }
    let result = async {
        let mut tried: Vec<String> = vec![];
        let mut last = Turn { exhausted: true, res: RunResult { error: Some("No available AI account in the chain".into()), ..Default::default() }, ..Default::default() };
        for acc_id in &chain {
            let keep = crate::warm::Keep::of(thread_id);
            let Some(acc) = accounts::get(acc_id) else { continue };
            if let Some(why) = accounts::unavailable_reason(&acc) { tried.push(format!("{} ({why})", s(&acc, "label"))); continue; }
            let t = get(thread_id).unwrap();
            let can_resume = os(&t, "session_id").is_some() && os(&t, "session_provider").as_deref() == Some(acc_id.as_str());
            let mut full = base_prompt.clone();
            if let Some(n) = same_files.as_ref().filter(|_| !is_command) { full = format!("{full}\n\n{n}"); }
            if is_command && s(&acc, "provider") == "codex" { full = crate::codex::prompt(&base_prompt, &crate::codex::skills(&acc, &cwd).await); }
            if !can_resume && os(&t, "session_id").is_some() && !is_command {
                full = format!("You are continuing a conversation that another assistant session started in this same working directory. Inspect the files / git state as needed.\n\n<previous_conversation>\n{}\n</previous_conversation>\n\nNew request:\n{}", transcript(thread_id), full);
            }
            if os(&t, "ai_account_id").as_deref() != Some(acc_id.as_str()) {
                db::run("UPDATE threads SET ai_account_id = ?1 WHERE id = ?2", &[acc_id, &thread_id]);
                add_message(thread_id, "system", "info", json!({ "text": format!("Running on {} ({})", s(&acc, "label"), s(&acc, "provider")) }), Some(acc_id));
                emit_thread(thread_id);
            }
            let cancel = Arc::new(Cancel::default());
            RUNNING.lock().unwrap().insert(thread_id.to_string(), cancel.clone());
            let tid = thread_id.to_string();
            let aid = acc_id.clone();
            let mut session = if can_resume { os(&t, "session_id") } else { None };
            let res = loop {
            let res = runner::run(RunOpts {
                account: &acc, cwd: &cwd, prompt: full.clone(),
                session_id: session.clone(),
                permission_mode: s(&t, "permission_mode"), extra_env: extra_env.clone(), mcp_config: mcp_config.clone(),
                model: crate::codex::model_for(&t, &s(&acc, "provider")), effort: os(&t, "effort"), system_note: system_note.clone(), scratch: Some(scratch.clone()), extra_dirs: extra_dirs.clone(), cancel: cancel.clone(), keep: Some(keep.clone()),
            }, |e| persist(&tid, &aid, e)).await;
            if !res.slept { break res; }
            let Some(res) = awake_again(res, &cancel).await else { break stopped() };
            add_message(thread_id, "system", "info", json!({ "text": "Continued after the PC was asleep" }), None);
            session = res.session_id.or(session);
            if session.is_some() { full = "Your previous turn was cut short because the PC went to sleep. Check what is already done (files, git state) and finish the original request without redoing completed steps. End with everything the request asked your final answer to contain.".into(); }
            };
            RUNNING.lock().unwrap().remove(thread_id);
            crate::skills::after_run(&acc);
            if res.rate_limited {
                accounts::set_limited(acc_id, res.reset_at);
                let until = res.reset_at.and_then(chrono::DateTime::from_timestamp_millis).map(|d| d.with_timezone(&chrono::Local).format("%d %b %H:%M").to_string()).unwrap_or("unknown".into());
                add_message(thread_id, "system", "info", json!({ "text": format!("{} hit its usage limit (resets ~{until}). Trying the next account...", s(&acc, "label")) }), Some(acc_id));
                bus::log("warn", format!("{} rate limited; reset ~{until}", s(&acc, "label")));
                tried.push(s(&acc, "label"));
                last = Turn { res, account_id: Some(acc_id.clone()), exhausted: false };
                continue;
            }
            return Turn { res, account_id: Some(acc_id.clone()), exhausted: false };
        }
        if !tried.is_empty() { add_message(thread_id, "error", "text", json!({ "text": format!("No account available. Tried: {}", tried.join(", ")) }), None); }
        last.exhausted = true;
        // Chats pick up again on their own when the first account's limit resets (planner jobs re-queue themselves instead).
        if os(&thread, "job_id").is_none() {
            let at = chain.iter().filter_map(|id| accounts::get(id)).filter_map(|a| a["limited_until"].as_i64()).filter(|t| *t > now()).min()
                .unwrap_or_else(|| now() + get_setting("default_limit_minutes", "60").parse::<i64>().unwrap_or(60) * 60_000);
            schedule_resume(thread_id, at, "usage limit reached");
        }
        last
    }.await;

    RUNNING.lock().unwrap().remove(thread_id);
    db::run("UPDATE threads SET status = 'idle', updated_at = ?1 WHERE id = ?2", &[&now(), &thread_id]);
    emit_thread(thread_id);
    // The agent's push_ticket works in its own process, whose changes to jobs and pull requests can't reach the window.
    bus::invalidate("jobs");
    bus::invalidate("prs");
    bus::invalidate("audit");
    Ok(result)
}

/// After a run was cut off by the PC going to sleep: waits for the internet, then gives the run back so it can go on. None
/// when Stop was pressed meanwhile.
async fn awake_again(res: RunResult, cancel: &Cancel) -> Option<RunResult> {
    crate::awake::online(std::time::Duration::from_secs(600), || cancel.is_cancelled()).await;
    (!cancel.is_cancelled()).then_some(res)
}
fn stopped() -> RunResult { RunResult { error: Some("Cancelled".into()), cancelled: true, ..Default::default() } }

/// One run that can only read files, outside the thread's own conversation (its usage counts for the thread, and Stop on the
/// thread stops it).
pub async fn read_only(tid: &str, acc: &Value, cwd: &str, prompt: String, extra_dirs: Vec<std::path::PathBuf>) -> RunResult {
    let cancel = Arc::new(Cancel::default());
    RUNNING.lock().unwrap().insert(tid.to_string(), cancel.clone());
    db::run("UPDATE threads SET status = 'running' WHERE id = ?1", &[&tid]);
    emit_thread(tid);
    let (t, aid) = (tid.to_string(), s(acc, "id"));
    let res = loop {
        let res = runner::run(RunOpts { account: acc, cwd, prompt: prompt.clone(), session_id: None, permission_mode: "read".into(), extra_env: vec![], mcp_config: None, model: None, effort: None, system_note: None, scratch: None, extra_dirs: extra_dirs.clone(), cancel: cancel.clone(), keep: None },
        |e| if matches!(e, Ev::Quota(_) | Ev::Result { .. }) { persist(&t, &aid, e) }).await;
        if !res.slept { break res; }
        if awake_again(res, &cancel).await.is_none() { break stopped(); }
    };
    RUNNING.lock().unwrap().remove(tid);
    db::run("UPDATE threads SET status = 'idle' WHERE id = ?1", &[&tid]);
    emit_thread(tid);
    res
}

fn schedule_resume(id: &str, at: i64, why: &str) {
    db::run("UPDATE threads SET resume_at = ?1, resume_note = ?2 WHERE id = ?3", &[&at, &why, &id]);
    let when = chrono::DateTime::from_timestamp_millis(at).map(|d| d.with_timezone(&chrono::Local).format("%d %b %H:%M").to_string()).unwrap_or_default();
    add_message(id, "system", "info", json!({ "text": format!("Will continue automatically at ~{when} ({why}). Press Stop or send a message to cancel.") }), None);
    emit_thread(id);
}

/// The accounts a chat may use right now: its own, plus same-provider fallbacks when enabled.
fn chat_chain(t: &Value) -> Vec<String> {
    let Some(primary) = os(t, "ai_account_id") else { return vec![] };
    let provider = accounts::get(&primary).map(|a| s(&a, "provider")).unwrap_or_default();
    let mut c = vec![primary.clone()];
    if get_setting("chat_auto_fallback", "1") == "1" {
        c.extend(accounts::list().into_iter().filter(|a| s(a, "id") != primary && s(a, "provider") == provider).map(|a| s(&a, "id")));
    }
    c
}

/// Startup: chats that were mid-turn when Otium Code closed continue shortly after it opens again.
pub fn recover_interrupted() {
    for t in db::all("SELECT * FROM threads WHERE status = 'running' AND job_id IS NULL", &[]) {
        db::run("UPDATE threads SET status = 'idle', resume_at = ?1, resume_note = 'Otium Code was closed mid-turn' WHERE id = ?2", &[&(now() + 5_000), &s(&t, "id")]);
    }
    cloud::forget_all();
    db::run("UPDATE threads SET status = 'idle' WHERE status = 'running'", &[]);
}

/// Background loop: resume chats whose time has come and that have an account available.
pub async fn resume_worker() {
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(20)).await;
        crate::awake::settled().await;
        for t in db::all("SELECT * FROM threads WHERE resume_at IS NOT NULL AND resume_at <= ?1 AND status != 'running'", &[&now()]) {
            let id = s(&t, "id");
            if RUNNING.lock().unwrap().contains_key(&id) || first_available(&chat_chain(&t)).is_none() { continue; }
            let why = os(&t, "resume_note").unwrap_or("interrupted".into());
            db::run("UPDATE threads SET resume_at = NULL, resume_note = NULL WHERE id = ?1", &[&id]);
            let prompt = format!("Continue where you left off: your previous turn was cut short ({why}). Check what is already done (files, git state) and finish the original request without redoing completed steps.");
            tauri::async_runtime::spawn(async move {
                let o = SendOpts { display_text: Some(format!("↻ Continued automatically ({why})")), ..Default::default() };
                if let Err(e) = send(&id, &prompt, o).await { add_message(&id, "error", "text", json!({ "text": e.to_string() }), None); }
            });
        }
    }
}

pub fn first_available(chain: &[String]) -> Option<Value> {
    chain.iter().filter_map(|id| accounts::get(id)).find(accounts::is_available)
}
