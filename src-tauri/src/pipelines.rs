//! Routing rules and the account graph.
//! Atlassian ──▶ Rule ──▶ AI accounts (primary, fallbacks)   Rule ──▶ Repo ──▶ Git account + Cloud accounts
use crate::{accounts, atlassian, bus, cloud, db, git};
use crate::util::*;
use serde_json::{json, Value};
use std::collections::HashMap;

pub fn list() -> Vec<Value> { db::all("SELECT * FROM pipelines ORDER BY created_at", &[]) }
pub fn get(id: &str) -> Option<Value> { db::get("SELECT * FROM pipelines WHERE id = ?1", &[&id]) }
pub fn chain(p: &Value) -> Vec<String> { ids(&s(p, "ai_chain")) }
/// A project's repos, default first. Projects from before multi-repo support have just their one repo_id.
pub fn repos_of(p: &Value) -> Vec<String> {
    let mut out: Vec<String> = os(p, "repo_id").into_iter().collect();
    for r in ids(&s(p, "repo_ids")) { if !out.contains(&r) { out.push(r); } }
    out
}
fn save_repos(id: &str, list: &[String]) {
    db::run("UPDATE pipelines SET repo_ids = ?1, repo_id = ?2 WHERE id = ?3", &[&serde_json::to_string(list).unwrap(), &list.first(), &id]);
}
pub fn public(p: &Value) -> Value { let mut v = p.clone(); v["ai_chain"] = json!(chain(p)); v["repo_ids"] = json!(repos_of(p)); v }

pub fn create(i: &Value) -> Value {
    let id = uid("pl_");
    let chain = ids_of(i, "ai_chain");
    let auto = if has(i, "auto_start") { b(i, "auto_start") as i64 } else { 1 };
    let perm = match s(i, "permission_mode").as_str() { "full" => "full", "auto" => "auto", _ => "edits" };
    db::run("INSERT INTO pipelines(id, label, atlassian_account_id, repo_id, ai_chain, jql_filter, auto_start, permission_mode, instructions, created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
        &[&id, &os(i, "label").unwrap_or("New project".into()), &os(i, "atlassian_account_id"), &os(i, "repo_id"), &serde_json::to_string(&chain).unwrap(),
          &os(i, "jql_filter"), &auto, &perm, &os(i, "instructions"), &now()]);
    bus::invalidate("graph");
    public(&get(&id).unwrap())
}

const TEXT: &[&str] = &["label", "atlassian_account_id", "repo_id", "jql_filter", "permission_mode", "instructions", "model", "effort", "check_ai", "codex_model", "review_status", "branch_template"];
const FLAGS: &[&str] = &["auto_start", "enabled", "watch_jira", "watch_jira_comments", "watch_confluence", "watch_pr_comments", "review_first", "fix_builds", "atl_write"];

pub fn update(id: &str, p: &Value) -> R<Value> {
    get(id).ok_or_else(|| anyhow::anyhow!("Project not found"))?;
    for k in TEXT { if has(p, k) { db::run(&format!("UPDATE pipelines SET {k} = ?1 WHERE id = ?2"), &[&os(p, k), &id]); } }
    for k in FLAGS { if has(p, k) { db::run(&format!("UPDATE pipelines SET {k} = ?1 WHERE id = ?2"), &[&(b(p, k) as i64), &id]); } }
    if p["ai_chain"].is_array() { db::run("UPDATE pipelines SET ai_chain = ?1 WHERE id = ?2", &[&p["ai_chain"].to_string(), &id]); }
    // repo_ids: the project's repos, default first (setting repo_id alone makes that repo the default and keeps the rest).
    if p["repo_ids"].is_array() { save_repos(id, &ids_of(p, "repo_ids")); }
    else if has(p, "repo_id") {
        let cur = get(id).unwrap();
        let mut list = repos_of(&cur);
        if let Some(r) = os(p, "repo_id") { list.retain(|x| x != &r); list.insert(0, r); }
        save_repos(id, &list);
    }
    // A different source must not flood the planner with old items: re-baseline on next poll.
    if has(p, "atlassian_account_id") || has(p, "jql_filter") { db::run("UPDATE pipelines SET baselined = 0 WHERE id = ?1", &[&id]); }
    bus::invalidate("graph");
    Ok(public(&get(id).unwrap()))
}

pub fn delete(id: &str) {
    db::run("DELETE FROM pipelines WHERE id = ?1", &[&id]);
    db::run("DELETE FROM graph_layout WHERE node_id = ?1", &[&id]);
    db::run("DELETE FROM inbox WHERE pipeline_id = ?1", &[&id]);
    bus::invalidate("graph");
    bus::invalidate("comments");
}

pub fn graph() -> Value {
    let layout: HashMap<String, (f64, f64)> = db::all("SELECT * FROM graph_layout", &[]).into_iter()
        .map(|r| (s(&r, "node_id"), (r["x"].as_f64().unwrap_or(0.0), r["y"].as_f64().unwrap_or(0.0)))).collect();
    let (ai, rules, gits, repos, clouds, atl) = (accounts::list(), list(), git::list_accounts(), git::list_repos(), cloud::list(), atlassian::list());
    // Default layout until the user drags things: sources | rules | AI on top; repos under rules with git + cloud to the right.
    let lower = 80.0 + (ai.len() as f64 * 115.0).max(rules.len() as f64 * 160.0).max(300.0);
    let slots: HashMap<&str, (f64, f64, f64)> = HashMap::from([
        ("atlassian", (40.0, 40.0, 140.0)), ("pipeline", (340.0, 40.0, 160.0)), ("ai", (660.0, 40.0, 115.0)),
        ("repo", (340.0, lower, 150.0)), ("git", (660.0, lower, 100.0)), ("cloud", (660.0, lower + (gits.len().max(1) as f64) * 100.0 + 20.0, 120.0)),
    ]);
    let mut counters: HashMap<&str, usize> = HashMap::new();
    let mut place = |id: &str, kind: &'static str| -> Value {
        if let Some((x, y)) = layout.get(id) { return json!({ "x": x, "y": y }); }
        let n = counters.entry(kind).or_insert(0);
        let (x, y, dy) = slots[kind];
        let pos = json!({ "x": x, "y": y + *n as f64 * dy });
        *n += 1;
        pos
    };
    let mut nodes = vec![];
    for a in &atl { nodes.push(json!({ "id": a["id"], "type": "atlassian", "position": place(&s(a, "id"), "atlassian"),
        "data": { "label": a["label"], "sub": os(a, "display_name").unwrap_or(s(a, "email")), "site": a["site_url"], "polling": b(a, "poll_enabled"), "error": a["last_poll_error"] } })); }
    for p in &rules { nodes.push(json!({ "id": p["id"], "type": "pipeline", "position": place(&s(p, "id"), "pipeline"), "data": public(p) })); }
    for a in &ai { let pa = accounts::public(a); nodes.push(json!({ "id": a["id"], "type": "ai", "position": place(&s(a, "id"), "ai"),
        "data": { "label": a["label"], "provider": a["provider"], "limited": pa["limited"], "limited_reason": pa["limited_reason"], "model": a["model"] } })); }
    for r in &repos { nodes.push(json!({ "id": r["id"], "type": "repo", "position": place(&s(r, "id"), "repo"), "data": { "label": r["label"], "slug": r["slug"], "base": r["base_branch"], "path": r["local_path"] } })); }
    for g in &gits { nodes.push(json!({ "id": g["id"], "type": "git", "position": place(&s(g, "id"), "git"), "data": { "label": g["label"], "provider": g["provider"] } })); }
    for c in &clouds { nodes.push(json!({ "id": c["id"], "type": "cloud", "position": place(&s(c, "id"), "cloud"),
        "data": { "label": c["label"], "provider": c["provider"], "environment": c["environment"], "account_ref": c["account_ref"], "region": c["region"], "allow_writes": b(c, "allow_writes") } })); }

    let mut edges = vec![];
    for p in &rules {
        let pid = s(p, "id");
        if let Some(a) = os(p, "atlassian_account_id") { edges.push(json!({ "id": format!("{a}->{pid}"), "source": a, "target": pid, "sourceHandle": "out", "targetHandle": "in", "data": { "kind": "source" } })); }
        for (n, aid) in chain(p).iter().enumerate() {
            edges.push(json!({ "id": format!("{pid}->{aid}"), "source": pid, "target": aid, "sourceHandle": "ai", "targetHandle": "in",
                "label": if n == 0 { "Primary".to_string() } else { format!("Fallback {n}") }, "data": { "kind": "ai", "order": n } }));
        }
        if let Some(r) = os(p, "repo_id") { edges.push(json!({ "id": format!("{pid}->{r}"), "source": pid, "target": r, "sourceHandle": "repo", "targetHandle": "in", "data": { "kind": "repo" } })); }
    }
    for r in &repos {
        let rid = s(r, "id");
        if let Some(g) = os(r, "git_account_id") { edges.push(json!({ "id": format!("{rid}->{g}"), "source": rid, "target": g, "sourceHandle": "out", "targetHandle": "in", "data": { "kind": "git" } })); }
        for c in ids(&s(r, "cloud_ids")) { edges.push(json!({ "id": format!("{rid}->{c}"), "source": rid, "target": c, "sourceHandle": "out", "targetHandle": "in", "label": "Deployed To", "data": { "kind": "cloud" } })); }
    }
    json!({ "nodes": nodes, "edges": edges })
}

/// One project's own graph: its Atlassian source, itself, its AI chain, its repo and that repo's git and cloud accounts.
/// Positions are kept per project ("<project>:<node>"), so arranging one project's screen doesn't move another's.
pub fn project_graph(pid: &str) -> R<Value> {
    let p = get(pid).ok_or_else(|| anyhow::anyhow!("Project not found"))?;
    let layout: HashMap<String, (f64, f64)> = db::all("SELECT * FROM graph_layout WHERE node_id LIKE ?1", &[&format!("{pid}:%")]).into_iter()
        .map(|r| (s(&r, "node_id")[pid.len() + 1..].to_string(), (r["x"].as_f64().unwrap_or(0.0), r["y"].as_f64().unwrap_or(0.0)))).collect();
    let pos = |id: &str, x: f64, y: f64| layout.get(id).map(|(x, y)| json!({ "x": x, "y": y })).unwrap_or(json!({ "x": x, "y": y }));
    let mut nodes = vec![json!({ "id": pid, "type": "pipeline", "position": pos(pid, 340.0, 160.0), "data": public(&p) })];
    let mut edges = vec![];
    if let Some(a) = os(&p, "atlassian_account_id").and_then(|x| atlassian::get(&x)) {
        let aid = s(&a, "id");
        nodes.push(json!({ "id": aid, "type": "atlassian", "position": pos(&aid, 20.0, 160.0),
            "data": { "label": a["label"], "sub": os(&a, "display_name").unwrap_or(s(&a, "email")), "site": a["site_url"], "polling": b(&a, "poll_enabled"), "error": a["last_poll_error"] } }));
        edges.push(json!({ "id": format!("{aid}->{pid}"), "source": aid, "target": pid, "sourceHandle": "out", "targetHandle": "in", "data": { "kind": "source" } }));
    }
    for (n, aid) in chain(&p).iter().enumerate() {
        let Some(a) = accounts::get(aid) else { continue };
        let pa = accounts::public(&a);
        nodes.push(json!({ "id": aid, "type": "ai", "position": pos(aid, 680.0, 40.0 + n as f64 * 115.0),
            "data": { "label": a["label"], "provider": a["provider"], "limited": pa["limited"], "limited_reason": pa["limited_reason"], "model": a["model"] } }));
        edges.push(json!({ "id": format!("{pid}->{aid}"), "source": pid, "target": aid, "sourceHandle": "ai", "targetHandle": "in",
            "label": if n == 0 { "Primary".to_string() } else { format!("Fallback {n}") }, "data": { "kind": "ai", "order": n } }));
    }
    let mut gits_seen: Vec<String> = vec![];
    let mut clouds_seen: Vec<String> = vec![];
    for (k, rid) in repos_of(&p).iter().enumerate() {
        let Some(r) = git::get_repo(rid) else { continue };
        let x = 120.0 + k as f64 * 300.0;
        nodes.push(json!({ "id": rid, "type": "repo", "position": pos(rid, x, 420.0), "data": { "label": r["label"], "slug": r["slug"], "base": r["base_branch"], "path": r["local_path"], "default": k == 0, "match": r["jira_match"] } }));
        edges.push(json!({ "id": format!("{pid}->{rid}"), "source": pid, "target": rid, "sourceHandle": "repo", "targetHandle": "in", "label": if k == 0 { json!("Default") } else { Value::Null }, "data": { "kind": "repo" } }));
        if let Some(g) = os(&r, "git_account_id").and_then(|x| git::get_account(&x)) {
            let gid = s(&g, "id");
            if !gits_seen.contains(&gid) {
                nodes.push(json!({ "id": gid, "type": "git", "position": pos(&gid, 120.0 + gits_seen.len() as f64 * 260.0, 640.0), "data": { "label": g["label"], "provider": g["provider"] } }));
                gits_seen.push(gid.clone());
            }
            edges.push(json!({ "id": format!("{rid}->{gid}"), "source": rid, "target": gid, "sourceHandle": "out", "targetHandle": "in", "data": { "kind": "git" } }));
        }
        for cid in ids(&s(&r, "cloud_ids")) {
            let Some(c) = cloud::get(&cid) else { continue };
            if !clouds_seen.contains(&cid) {
                nodes.push(json!({ "id": cid, "type": "cloud", "position": pos(&cid, 120.0 + clouds_seen.len() as f64 * 260.0, 800.0),
                    "data": { "label": c["label"], "provider": c["provider"], "environment": c["environment"], "account_ref": c["account_ref"], "region": c["region"], "allow_writes": b(&c, "allow_writes") } }));
                clouds_seen.push(cid.clone());
            }
            edges.push(json!({ "id": format!("{rid}->{cid}"), "source": rid, "target": cid, "sourceHandle": "out", "targetHandle": "in", "data": { "kind": "cloud" } }));
        }
    }
    // Other projects using the same repo (its folder is shared with them).
    let mine = repos_of(&p);
    let shared: Vec<Value> = list().into_iter().filter(|x| s(x, "id") != pid && repos_of(x).iter().any(|r| mine.contains(r))).map(|x| json!({ "id": x["id"], "label": x["label"] })).collect();
    Ok(json!({ "nodes": nodes, "edges": edges, "sharedRepoWith": shared }))
}

pub fn save_layout(positions: &Value) {
    for p in positions.as_array().cloned().unwrap_or_default() {
        db::run("INSERT INTO graph_layout(node_id, x, y) VALUES(?1,?2,?3) ON CONFLICT(node_id) DO UPDATE SET x = excluded.x, y = excluded.y",
            &[&s(&p, "id"), &p["x"].as_f64().unwrap_or(0.0), &p["y"].as_f64().unwrap_or(0.0)]);
    }
}

fn kind(id: &str) -> &str { id.split('_').next().unwrap_or("") }

fn add_id(table: &str, col: &str, row: &str, item: &str) {
    let cur = db::get(&format!("SELECT {col} AS v FROM {table} WHERE id = ?1"), &[&row]).map(|r| ids(&s(&r, "v"))).unwrap_or_default();
    if cur.iter().any(|x| x == item) { return; }
    let mut next = cur;
    next.push(item.to_string());
    db::run(&format!("UPDATE {table} SET {col} = ?1 WHERE id = ?2"), &[&serde_json::to_string(&next).unwrap(), &row]);
}
fn remove_id(table: &str, col: &str, row: &str, item: &str) {
    let cur = db::get(&format!("SELECT {col} AS v FROM {table} WHERE id = ?1"), &[&row]).map(|r| ids(&s(&r, "v"))).unwrap_or_default();
    let next: Vec<String> = cur.into_iter().filter(|x| x != item).collect();
    db::run(&format!("UPDATE {table} SET {col} = ?1 WHERE id = ?2"), &[&serde_json::to_string(&next).unwrap(), &row]);
}

const OK: &[&str] = &["at>pl", "pl>ai", "pl>repo", "repo>git", "repo>cloud"];

/// Apply a drawn edge (either direction).
pub fn connect(source: &str, target: &str) -> R<()> {
    let (mut sx, mut tx) = (source.to_string(), target.to_string());
    let pair = format!("{}>{}", kind(&sx), kind(&tx));
    if !OK.contains(&pair.as_str()) && OK.contains(&format!("{}>{}", kind(&tx), kind(&sx)).as_str()) { std::mem::swap(&mut sx, &mut tx); }
    match format!("{}>{}", kind(&sx), kind(&tx)).as_str() {
        "at>pl" => { db::run("UPDATE pipelines SET atlassian_account_id = ?1, baselined = 0 WHERE id = ?2", &[&sx, &tx]); }
        "pl>ai" => add_id("pipelines", "ai_chain", &sx, &tx),
        "pl>repo" => { if let Some(p) = get(&sx) { let mut l = repos_of(&p); if !l.contains(&tx) { l.push(tx.clone()); } save_repos(&sx, &l); } }
        "repo>git" => { db::run("UPDATE repos SET git_account_id = ?1 WHERE id = ?2", &[&tx, &sx]); }
        "repo>cloud" => add_id("repos", "cloud_ids", &sx, &tx),
        _ => anyhow::bail!("Connect: Atlassian → Project, Project → AI account / Repo, Repo → Git account / Cloud account"),
    }
    bus::invalidate("graph");
    bus::invalidate("accounts");
    Ok(())
}

pub fn disconnect(source: &str, target: &str) {
    match format!("{}>{}", kind(source), kind(target)).as_str() {
        "at>pl" => { db::run("UPDATE pipelines SET atlassian_account_id = NULL WHERE id = ?1 AND atlassian_account_id = ?2", &[&target, &source]); }
        "pl>ai" => remove_id("pipelines", "ai_chain", source, target),
        "pl>repo" => { if let Some(p) = get(source) { let l: Vec<String> = repos_of(&p).into_iter().filter(|x| x != target).collect(); save_repos(source, &l); } }
        "repo>git" => { db::run("UPDATE repos SET git_account_id = NULL WHERE id = ?1 AND git_account_id = ?2", &[&source, &target]); }
        "repo>cloud" => remove_id("repos", "cloud_ids", source, target),
        _ => {}
    }
    bus::invalidate("graph");
    bus::invalidate("accounts");
}
