//! Jira / Confluence tools (read and write) for agents, served over MCP (stdio JSON-RPC).
//! Claude/Codex start this same executable with AGENTDECK_MCP=1; it reads the Atlassian accounts from the
//! Otium Code database itself, so API tokens never enter the agent's environment or prompt.
use crate::{atlassian, db, md, secrets};
use crate::util::*;
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::path::PathBuf;

const MAX_OUT: usize = 60_000;

/// The planner ticket this agent works on (project id, ticket key), found from AGENTDECK_THREAD.
static TICKET: std::sync::OnceLock<Option<(String, String)>> = std::sync::OnceLock::new();
fn ticket() -> Option<(String, String)> {
    TICKET.get_or_init(|| crate::planner::ticket_of_thread(&std::env::var("AGENTDECK_THREAD").ok()?)).clone()
}
/// Every repo of the ticket's project (for the pull request tools).
fn all_project_repos() -> Vec<Value> {
    ticket().and_then(|(pid, _)| crate::pipelines::get(&pid)).map(|p| crate::pipelines::repos_of(&p).iter().filter_map(|r| crate::git::get_repo(r)).collect()).unwrap_or_default()
}
/// A project repo by label, slug or id (exact first, then partial). Empty `want` with one repo: that one.
fn find_repo(want: &str) -> R<Value> {
    let repos = all_project_repos();
    let want = want.trim().to_lowercase();
    if want.is_empty() && repos.len() == 1 { return Ok(repos[0].clone()); }
    repos.iter().find(|r| s(r, "label").to_lowercase() == want || s(r, "slug").to_lowercase() == want || s(r, "id") == want)
        .or_else(|| (!want.is_empty()).then(|| repos.iter().find(|r| s(r, "label").to_lowercase().contains(&want) || s(r, "slug").to_lowercase().ends_with(&want))).flatten())
        .cloned().ok_or_else(|| anyhow::anyhow!("Say which repository in `repo`. This project's repositories: {}", repos.iter().map(|r| s(r, "label")).collect::<Vec<_>>().join(", ")))
}

/// The project's repos when it has more than one (for add_project_repo).
fn project_repos() -> Vec<Value> {
    let all: Vec<Value> = ticket().and_then(|(pid, _)| crate::pipelines::get(&pid)).map(|p| crate::pipelines::repos_of(&p).iter().filter_map(|r| crate::git::get_repo(r)).collect()).unwrap_or_default();
    if all.len() > 1 { all } else { vec![] }
}

/// Entry point when the exe is started as an MCP server. Returns false if this process isn't one.
pub fn main() -> bool {
    if std::env::var("AGENTDECK_MCP").ok().as_deref() != Some("1") { return false; }
    // The agent's "push nowhere" git setting is for its own commands, not for Otium Code's push_ticket.
    for k in ["GIT_CONFIG_COUNT", "GIT_CONFIG_KEY_0", "GIT_CONFIG_VALUE_0"] { std::env::remove_var(k); }
    let Ok(home) = std::env::var("AGENTDECK_HOME") else { return true };
    if db::init(PathBuf::from(home)).is_err() || secrets::init_existing().is_err() { return true; }
    let allowed: Vec<String> = std::env::var("AGENTDECK_MCP_ACCOUNTS").unwrap_or_default().split(',').filter(|x| !x.is_empty()).map(String::from).collect();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let Ok(msg) = serde_json::from_str::<Value>(line.trim()) else { continue };
        let Some(id) = msg.get("id").cloned() else { continue }; // notifications need no answer
        let reply = match s(&msg, "method").as_str() {
            "initialize" => json!({ "jsonrpc": "2.0", "id": id, "result": {
                "protocolVersion": msg["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "agentdeck", "version": env!("CARGO_PKG_VERSION") } } }),
            "ping" => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
            "tools/list" => json!({ "jsonrpc": "2.0", "id": id, "result": { "tools": tools(&allowed) } }),
            "tools/call" => {
                let name = s(&msg["params"], "name");
                let args = msg["params"]["arguments"].clone();
                // Nothing runs unless the check passed (it also refuses tools this project may not use).
                let (text, is_error) = match check_args(&name, &args, &allowed).and_then(|_| rt.block_on(call(&name, &args, &allowed))) {
                    Ok(v) => (truncate(&if v.is_string() { v.as_str().unwrap().to_string() } else { serde_json::to_string_pretty(&v).unwrap() }, MAX_OUT), false),
                    Err(e) => (e.to_string(), true),
                };
                // Something the agent should know about another ticket goes along with the answer.
                let told = std::env::var("AGENTDECK_THREAD").ok().and_then(|t| crate::between::take_notice(&crate::between::notice_file(&t)));
                let mut content = vec![json!({ "type": "text", "text": text })];
                if let Some(t) = told { content.push(json!({ "type": "text", "text": t })); }
                json!({ "jsonrpc": "2.0", "id": id, "result": { "content": content, "isError": is_error } })
            }
            m => json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": format!("Unknown method {m}") } }),
        };
        let _ = writeln!(out, "{reply}");
        let _ = out.flush();
    }
    true
}

/// Reject calls with missing required arguments before touching Atlassian, with a message that lets the agent retry correctly
/// (agents sometimes call a deferred tool before its schema has loaded, sending `{}`).
fn check_args(name: &str, args: &Value, allowed: &[String]) -> R<Value> {
    let all = tools(allowed);
    let Some(t) = all.as_array().and_then(|a| a.iter().find(|t| s(t, "name") == name)) else { anyhow::bail!("Unknown tool {name}") };
    let schema = &t["inputSchema"];
    let missing: Vec<String> = schema["required"].as_array().cloned().unwrap_or_default().iter().filter_map(|r| r.as_str())
        .filter(|r| match &args[*r] { Value::Null => true, Value::String(x) => x.trim().is_empty(), _ => false }).map(String::from).collect();
    if missing.is_empty() { return Ok(Value::Null); }
    let params: Vec<String> = schema["properties"].as_object().map(|o| o.iter().map(|(k, v)| {
        let req = schema["required"].as_array().map(|r| r.iter().any(|x| x == k)).unwrap_or(false);
        format!("- {k} ({}{}){}", s(v, "type"), if req { ", required" } else { "" }, os(v, "description").map(|d| format!(": {d}")).unwrap_or_default())
    }).collect()).unwrap_or_default();
    anyhow::bail!("Missing required argument(s): {}. Call {name} again with its arguments:\n{}", missing.join(", "), params.join("\n"))
}

fn accounts(allowed: &[String]) -> Vec<Value> {
    atlassian::list().into_iter().filter(|a| allowed.is_empty() || allowed.contains(&s(a, "id"))).collect()
}

fn pick(args: &Value, allowed: &[String]) -> R<Value> {
    let all = accounts(allowed);
    let want = s(args, "account").to_lowercase();
    if want.is_empty() {
        return all.into_iter().next().ok_or_else(|| anyhow::anyhow!("No Atlassian account is connected in Otium Code"));
    }
    all.into_iter().find(|a| s(a, "id") == want || s(a, "label").to_lowercase() == want || s(a, "site_url").to_lowercase().contains(&want))
        .ok_or_else(|| anyhow::anyhow!("Unknown account \"{want}\"; call list_atlassian_accounts"))
}

fn tools(allowed: &[String]) -> Value {
    let names: Vec<String> = accounts(allowed).iter().map(|a| format!("{} ({})", s(a, "label"), s(a, "site_url"))).collect();
    let acct = json!({ "type": "string", "description": format!("Which Atlassian account (label or site). Default: the first. Available: {}", names.join("; ")) });
    let mk = |write: bool| { let acct = acct.clone(); move |name: &str, desc: &str, props: Value, req: &[&str]| {
        let mut p = props;
        p["account"] = acct.clone();
        json!({ "name": name, "description": desc, "inputSchema": { "type": "object", "properties": p, "required": req },
                "annotations": { "readOnlyHint": !write, "destructiveHint": false } })
    } };
    let (t, w) = (mk(false), mk(true));
    let text = |d: &str| json!({ "type": "string", "description": d });
    let mut list = json!([
        t("list_atlassian_accounts", "List the Atlassian (Jira/Confluence) accounts Otium Code can read.", json!({}), &[]),
        t("jira_search", "Search Jira issues with JQL. Use `assignee = currentUser()` for the user's own tickets, e.g. `assignee = currentUser() AND statusCategory != Done ORDER BY priority DESC, updated DESC`.",
          json!({ "jql": { "type": "string" }, "max_results": { "type": "integer", "description": "1-100, default 30" } }), &["jql"]),
        t("jira_get_issue", "Read one Jira issue: description, status, people and all comments, as plain text.", json!({ "key": { "type": "string", "description": "e.g. PAY-483" } }), &["key"]),
        t("confluence_search", "Search Confluence with CQL, e.g. `text ~ \"statement parser\" AND type = page`.", json!({ "cql": { "type": "string" }, "start": { "type": "integer", "description": "Offset for the next page (default 0)" }, "limit": { "type": "integer", "description": "Results per page, up to 100 (default 25)" } }), &["cql"]),
        t("confluence_get_page", "Read a Confluence page as plain text.", json!({ "page_id": { "type": "string" } }), &["page_id"]),
        t("confluence_my_tasks", "List open Confluence tasks assigned to the user.", json!({}), &[]),
        t("confluence_spaces", "List Confluence spaces (id, key, name).", json!({}), &[]),
        t("jira_list_transitions", "List the status changes currently possible for an issue.", json!({ "key": text("Issue key") }), &["key"]),
        t("jira_find_user", "Find Jira people by name or email: accountId and display name, for tagging them in a comment.", json!({ "query": text("Name or email, e.g. Sam") }), &["query"]),
        w("jira_add_comment", "Add a comment to a Jira issue. Markdown (bold, `code`, lists, tables, links) becomes real Jira formatting. To tag someone, write @[Their Name] (or [~accountid:ID] with an id from jira_find_user, or authorId / assigneeId / reporterId in jira_get_issue): it becomes a real mention that notifies them.", json!({ "key": text("Issue key"), "text": text("Comment") }), &["key", "text"]),
        w("jira_transition", "Move a Jira issue to another status (e.g. \"In Progress\", \"Done\"). Use a name or id from jira_list_transitions.",
          json!({ "key": text("Issue key"), "transition": text("Transition or target status name, or id") }), &["key", "transition"]),
        w("jira_create_issue", "Create a Jira issue. To tag someone, write @[Their Name] (or [~accountid:ID] with an id from jira_find_user, or authorId / assigneeId / reporterId in jira_get_issue): it becomes a real mention that notifies them.", json!({ "project": text("Project key, e.g. SHOP"), "summary": text("Title"), "description": text("Markdown"),
          "issue_type": text("Default Task"), "labels": { "type": "array", "items": { "type": "string" } }, "assign_to_me": { "type": "boolean" } }), &["project", "summary"]),
        w("jira_update_issue", "Change a Jira issue's summary, description, labels or assignee.", json!({ "key": text("Issue key"), "summary": text("New title"),
          "description": text("New description (replaces the old one)"), "labels": { "type": "array", "items": { "type": "string" }, "description": "Replaces all labels" },
          "assignee": text("\"me\" to assign to the user, \"none\" to unassign") }), &["key"]),
        w("confluence_create_page", "Create a Confluence page. Body is Markdown; it becomes real formatting.",
          json!({ "space": text("Space key or id"), "title": text("Title"), "body": text("Content"), "parent_id": text("Optional parent page id") }), &["space", "title", "body"]),
        w("confluence_update_page", "Replace (or append to) a Confluence page's content and/or title.", json!({ "page_id": text("Page id"), "title": text("New title"),
          "body": text("Content, same format as confluence_create_page"), "append": { "type": "boolean", "description": "Add to the end instead of replacing" } }), &["page_id"]),
        w("confluence_add_comment", "Add a comment to a Confluence page.", json!({ "page_id": text("Page id"), "text": text("Comment") }), &["page_id", "text"]),
    ]);
    if let Some((pid, issue)) = ticket() {
        let a = list.as_array_mut().unwrap();
        a.extend(crate::between::tool(&pid, &issue));
        a.push(json!({ "name": "update_branch",
            "description": format!("Bring {issue}'s branch up to date: merges the latest base branch (or `from`) into it in every repository of the ticket and reports conflicted files. Use it when the user says the pull request has merge conflicts. Works only for repositories whose pull request is approved (conflicts are resolved after approval, so reviewers see the change itself); tell the user if it isn't approved yet. Then resolve the conflicts and call push_ticket."),
            "inputSchema": { "type": "object", "properties": { "from": { "type": "string", "description": "Branch to merge in. Default: each repository's base branch (the PR's target)." } }, "required": [] },
            "annotations": { "readOnlyHint": false, "destructiveHint": false } }));
        a.push(json!({ "name": "push_ticket",
            "description": format!("Finish any merge, commit, and push {issue}'s branch in every repository that has new work; updates its pull requests (or opens them). Refuses while conflicts are left. Moves the ticket to In Review in Jira when no decision is pending. {}", crate::review::RULE),
            "inputSchema": { "type": "object", "properties": { "message": { "type": "string", "description": "Commit message (optional)" }, "summary": { "type": "string", "description": "PR description, used only when a new PR is opened" }, "pending_decision": { "type": "string", "description": "\"none\", or who must still decide what" } }, "required": ["pending_decision"] },
            "annotations": { "readOnlyHint": false, "destructiveHint": false } }));
        a.push(crate::proof::tool());
        a.push(json!({ "name": "list_pull_requests",
            "description": format!("Pull requests in this project's repositories, read live from Bitbucket/GitHub/GitLab: {issue}'s own PRs (with their state: open, merged or declined) and every open PR (anyone's). Use it to check what is open or merged before saying so."),
            "inputSchema": { "type": "object", "properties": { "repo": { "type": "string", "description": "Only this repository (optional)" } }, "required": [] },
            "annotations": { "readOnlyHint": true, "destructiveHint": false } }));
        a.push(json!({ "name": "get_pull_request",
            "description": "One pull request, read live: title, description, state, branches, approvals and all comments.",
            "inputSchema": { "type": "object", "properties": { "repo": { "type": "string", "description": "Repository name" }, "id": { "type": "string", "description": "PR number" } }, "required": [] },
            "annotations": { "readOnlyHint": true, "destructiveHint": false } }));
        a.push(json!({ "name": "update_pull_request",
            "description": format!("Change the title and/or description of one of {issue}'s open pull requests (one from its branch). Without `id`, the ticket's PR in that repository."),
            "inputSchema": { "type": "object", "properties": { "repo": { "type": "string", "description": "Repository name" }, "id": { "type": "string", "description": "PR number (optional)" },
                "title": { "type": "string" }, "description": { "type": "string", "description": "Replaces the whole description" } }, "required": [] },
            "annotations": { "readOnlyHint": false, "destructiveHint": false } }));
    }
    if !may_write_atlassian() {
        list.as_array_mut().unwrap().retain(|t| t["annotations"]["readOnlyHint"] == true || !(s(t, "name").starts_with("jira_") || s(t, "name").starts_with("confluence_")));
    }
    let repos = project_repos();
    if !repos.is_empty() {
        list.as_array_mut().unwrap().push(json!({ "name": "add_project_repo",
            "description": format!("Add another repository of this project to the ticket you're working on: creates a git worktree on the ticket's branch and returns its path. Otium Code opens a pull request in every repository you change. Repositories: {}", repos.iter().map(|r| s(r, "label")).collect::<Vec<_>>().join(", ")),
            "inputSchema": { "type": "object", "properties": { "repo": { "type": "string", "description": "Repository name, e.g. shop-web" } }, "required": [] },
            "annotations": { "readOnlyHint": false, "destructiveHint": false } }));
    }
    list
}

/// Swap bulky HTML fields for plain text.
fn textify(mut v: Value) -> Value {
    if let Some(o) = v.as_object_mut() {
        // Icon / avatar / self links cost tokens and carry nothing the agent can use.
        o.retain(|k, _| !(k.ends_with("Icon") || k.ends_with("IconUrl") || k == "iconUrl" || k == "avatarUrls" || k == "self"));
        for k in ["descriptionHtml", "html"] {
            if let Some(h) = o.remove(k) { o.insert(if k == "html" { "text".into() } else { "description".into() }, json!(html_to_text(h.as_str().unwrap_or("")))); }
        }
        for (_, x) in o.iter_mut() { if x.is_array() || x.is_object() { *x = textify(x.take()); } }
    } else if let Some(a) = v.as_array_mut() {
        for x in a.iter_mut() { *x = textify(x.take()); }
    }
    v
}

async fn call(name: &str, args: &Value, allowed: &[String]) -> R<Value> {
    if name == "update_branch" || name == "push_ticket" {
        let (pid, issue) = ticket().ok_or_else(|| anyhow::anyhow!("This thread isn't working on a planner ticket"))?;
        let opt = |k: &str| os(args, k).filter(|x| !x.trim().is_empty());
        if let Some(f) = opt("from") { if f.starts_with('-') || f.contains("..") || f.contains(' ') { anyhow::bail!("Not a valid branch name"); } }
        return Ok(json!(if name == "update_branch" { crate::planner::update_ticket_branch(&pid, &issue, opt("from")).await? }
            else { crate::planner::push_ticket(&pid, &issue, opt("message"), opt("summary"), crate::review::parse(&opt("pending_decision").unwrap_or_default())).await? }));
    }
    if name == "look_up_ticket" {
        let (pid, issue) = ticket().ok_or_else(|| anyhow::anyhow!("This thread isn't working on a planner ticket"))?;
        return Ok(json!(crate::between::look_up(&pid, &issue, args)?));
    }
    if name == "record_evidence" {
        let (pid, issue) = ticket().ok_or_else(|| anyhow::anyhow!("This thread isn't working on a planner ticket"))?;
        return Ok(json!(crate::proof::record(&pid, &issue, &std::env::var("AGENTDECK_THREAD").unwrap_or_default(), args)?));
    }
    if name == "add_project_repo" {
        let (pid, issue) = ticket().ok_or_else(|| anyhow::anyhow!("This thread isn't working on a multi-repository ticket"))?;
        // Agents sometimes name the argument differently (e.g. "name"); take any of them.
        let want = ["repo", "name", "repository", "repo_name", "slug"].iter().find_map(|k| os(args, k).filter(|x| !x.trim().is_empty()))
            .unwrap_or_default().trim().to_lowercase();
        let repos = project_repos();
        if want.is_empty() { anyhow::bail!("Say which repository in `repo`. This project's repositories: {}", repos.iter().map(|r| s(r, "label")).collect::<Vec<_>>().join(", ")); }
        let r = repos.iter().find(|r| s(r, "label").to_lowercase() == want || s(r, "slug").to_lowercase() == want || s(r, "id") == want)
            .or_else(|| repos.iter().find(|r| s(r, "label").to_lowercase().contains(&want) || s(r, "slug").to_lowercase().ends_with(&want)))
            .ok_or_else(|| anyhow::anyhow!("No repository \"{want}\" in this project. Its repositories: {}", repos.iter().map(|r| s(r, "label")).collect::<Vec<_>>().join(", ")))?;
        let wt = crate::planner::add_ticket_repo(&pid, &issue, r).await?;
        return Ok(json!(format!("Worktree for {} ready at {} (branch of {issue}). Work there; Otium Code commits, pushes and opens a pull request for it when you finish.", s(r, "label"), wt.display())));
    }
    if name == "list_pull_requests" || name == "get_pull_request" || name == "update_pull_request" {
        let (pid, issue) = ticket().ok_or_else(|| anyhow::anyhow!("This thread isn't working on a planner ticket"))?;
        let w = crate::planner::work_item(&pid, &issue).unwrap_or(json!({}));
        let mine = crate::planner::ticket_repos(&w);
        let branch = s(&w, "branch");
        let pr_of = |rid: &str| mine.iter().find(|e| s(e, "repo_id") == rid).and_then(|e| os(e, "pr_id"))
            .or_else(|| (mine.is_empty() && crate::pipelines::get(&pid).and_then(|p| os(&p, "repo_id")).as_deref() == Some(rid)).then(|| os(&w, "pr_id")).flatten());
        let want = os(args, "repo").unwrap_or_default();
        if name == "list_pull_requests" {
            let repos = if want.trim().is_empty() { all_project_repos() } else { vec![find_repo(&want)?] };
            let mut out = vec![];
            for r in repos {
                let label = s(&r, "label");
                let ticket_pr = match pr_of(&s(&r, "id")) {
                    Some(id) => crate::git::get_pr(&r, &id).await.map(|p| json!({ "id": p["id"], "title": p["title"], "state": p["state"], "url": p["url"], "branch": p["branch"] }))
                        .unwrap_or_else(|e| json!({ "id": id, "error": e.to_string() })),
                    None => Value::Null,
                };
                let open = match crate::git::open_prs(&r).await {
                    Ok(v) => json!(v.iter().map(|p| json!({ "id": p["id"], "title": p["title"], "author": p["author"], "branch": p["branch"], "base": p["base"], "url": p["url"], "updated": p["updated"] })).collect::<Vec<_>>()),
                    Err(e) => json!(format!("could not read: {e}")),
                };
                out.push(json!({ "repo": label, "ticket_pr": ticket_pr, "open": open }));
            }
            return Ok(json!({ "ticket": issue, "ticket_branch": branch, "repos": out }));
        }
        let r = find_repo(&want)?;
        let id = os(args, "id").filter(|x| !x.trim().is_empty()).map(|x| x.trim().trim_start_matches('#').to_string()).or_else(|| pr_of(&s(&r, "id")))
            .ok_or_else(|| anyhow::anyhow!("{issue} has no pull request in {}; give `id`", s(&r, "label")))?;
        let pr = crate::git::get_pr(&r, &id).await?;
        if name == "get_pull_request" {
            let comments = crate::git::pr_comments(&r, &id).await.unwrap_or_default();
            let approval = crate::git::pr_approval(&r, &id).await.ok();
            return Ok(json!({ "repo": s(&r, "label"), "pr": pr, "approved": approval.as_ref().map(|a| a.0), "approved_by": approval.map(|a| a.1),
                "comments": comments.iter().map(|c| json!({ "author": c["author"], "body": c["body"], "path": c["path"], "line": c["line"], "created": c["created"] })).collect::<Vec<_>>() }));
        }
        let own = pr_of(&s(&r, "id")).as_deref() == Some(id.as_str()) || s(&pr, "branch").eq_ignore_ascii_case(&branch);
        if !own { anyhow::bail!("PR #{id} in {} isn't {issue}'s (its branch is {}); only the ticket's own pull requests can be changed", s(&r, "label"), s(&pr, "branch")); }
        if s(&pr, "state") != "open" { anyhow::bail!("PR #{id} in {} is {}; it can't be changed. push_ticket opens a new PR for new work", s(&r, "label"), s(&pr, "state")); }
        let (title, body) = (os(args, "title").filter(|x| !x.trim().is_empty()), os(args, "description"));
        if title.is_none() && body.is_none() { anyhow::bail!("Give a new `title` and/or `description`"); }
        crate::git::update_pull_request(&r, &id, title.as_deref(), body.as_deref()).await?;
        crate::audit::add("Agent", "Edited a pull request", &format!("{} #{id}", s(&r, "label")), &issue);
        return Ok(json!(format!("Updated PR #{id} in {}: {}", s(&r, "label"), s(&pr, "url"))));
    }
    if name == "list_atlassian_accounts" {
        return Ok(json!(accounts(allowed).iter().map(|a| json!({ "label": a["label"], "site": a["site_url"], "user": a["display_name"], "email": a["email"] })).collect::<Vec<_>>()));
    }
    let a = pick(args, allowed)?;
    Ok(textify(match name {
        "jira_search" => atlassian::search_issues(&a, &s(args, "jql"), oi(args, "max_results").unwrap_or(30).clamp(1, 100), None).await?,
        "jira_get_issue" => atlassian::get_issue(&a, &s(args, "key")).await?,
        "confluence_search" => atlassian::search_confluence(&a, &s(args, "cql"), oi(args, "start").unwrap_or(0), oi(args, "limit").unwrap_or(25).min(100)).await?,
        "confluence_get_page" => atlassian::get_page(&a, &s(args, "page_id")).await?,
        "confluence_my_tasks" => json!(atlassian::my_confluence_tasks(&a).await?),
        "confluence_spaces" => atlassian::list_spaces(&a).await?,
        "jira_find_user" => json!(find_users(&a, &s(args, "query")).await?),
        _ => {
            let r = write(name, args, &a).await?;
            if name != "jira_list_transitions" {
                let on = ["key", "page_id", "project", "space"].iter().find_map(|k| os(args, k)).unwrap_or_default();
                crate::audit::add("Agent", &name.replace('_', " "), &on, &os(&r, "key").or(os(&r, "url")).unwrap_or_default());
            }
            r
        }
    }))
}

async fn find_users(a: &Value, query: &str) -> R<Vec<Value>> {
    let r = atlassian::req(a, "GET", &format!("/rest/api/3/user/search?maxResults=10&query={}", enc(query)), None).await?;
    Ok(r.as_array().cloned().unwrap_or_default().iter().filter(|u| s(u, "accountType") == "atlassian" && u["active"].as_bool() != Some(false))
        .map(|u| json!({ "accountId": u["accountId"], "name": u["displayName"], "email": u["emailAddress"] })).collect())
}

/// `@[Name]` -> `[~accountid:ID]` when exactly one active person matches (else left as plain "@Name"), so md::adf()
/// can turn it into a mention.
async fn resolve_mentions(a: &Value, text: &str) -> String {
    let re = regex::Regex::new(r"@\[([^\]\n]{1,80})\]").unwrap();
    let mut out = String::new();
    let mut last = 0;
    for m in re.captures_iter(text) {
        let whole = m.get(0).unwrap();
        let who = m[1].trim();
        out += &text[last..whole.start()];
        last = whole.end();
        if who.contains(':') || (who.len() >= 20 && who.chars().all(|c| c.is_ascii_hexdigit())) { out += &format!("[~accountid:{who}]"); continue; }
        let found = find_users(a, who).await.unwrap_or_default();
        let exact: Vec<&Value> = found.iter().filter(|u| s(u, "name").eq_ignore_ascii_case(who)).collect();
        let pick = if exact.len() == 1 { Some(exact[0]) } else if found.len() == 1 { found.first() } else { None };
        match pick { Some(u) => out += &format!("[~accountid:{}]", s(u, "accountId")), None => out += &format!("@{who}") }
    }
    out += &text[last..];
    out
}

/// Send an issue or comment whose `field` is markdown: formatted, or as plain text if Jira refuses the formatted document.
async fn send_formatted(a: &Value, method: &str, path: &str, mut body: Value, at: &[&str], text: &str) -> R<Value> {
    fn slot<'v>(v: &'v mut Value, at: &[&str]) -> &'v mut Value { let mut x = v; for k in at { x = &mut x[*k]; } x }
    *slot(&mut body, at) = md::adf(text);
    match atlassian::req(a, method, path, Some(body.clone())).await {
        Err(e) if e.to_string().starts_with("Atlassian 400") && !text.trim().is_empty() => {
            *slot(&mut body, at) = md::plain_adf(text);
            atlassian::req(a, method, path, Some(body)).await.map_err(|_| e)
        }
        r => r,
    }
}

fn enc(x: &str) -> String { urlencoding::encode(x).to_string() }

/// A project can keep its agents from changing Jira and Confluence.
/// Read each time, so a change in the project applies at once. Only a chat that belongs to no project is free of it: when a
/// ticket's project can't be read, the answer is no.
fn may_write_atlassian() -> bool {
    let id = std::env::var("AGENTDECK_THREAD").unwrap_or_default();
    let Some(t) = crate::threads::get(&id) else { return false };
    let project = crate::planner::ticket_of_thread(&id).map(|x| x.0)
        .or_else(|| crate::db::get("SELECT pipeline_id FROM jobs WHERE id = ?1", &[&os(&t, "job_id")?]).and_then(|j| os(&j, "pipeline_id")));
    match project { Some(p) => crate::pipelines::get(&p).is_some_and(|p| b(&p, "atl_write")), None => os(&t, "job_id").is_none() }
}
#[cfg(test)]
pub fn allowed_for_test(thread: &str, tool: &str) -> bool {
    std::env::set_var("AGENTDECK_THREAD", thread);
    check_args(tool, &json!({ "key": "K-1", "text": "x" }), &[]).is_ok()
}

async fn write(name: &str, args: &Value, a: &Value) -> R<Value> {
    use atlassian::req;
    if name != "jira_list_transitions" && !may_write_atlassian() { anyhow::bail!("This project doesn't let agents change Jira or Confluence"); }
    let key = s(args, "key");
    Ok(match name {
        "jira_list_transitions" => {
            let r = req(a, "GET", &format!("/rest/api/3/issue/{}/transitions", enc(&key)), None).await?;
            json!(r["transitions"].as_array().cloned().unwrap_or_default().iter().map(|t| json!({ "id": t["id"], "name": t["name"], "to": t["to"]["name"] })).collect::<Vec<_>>())
        }
        "jira_add_comment" => {
            // Recorded as our own, so the poller doesn't treat the agent's comment as new work (no tag in the text).
            let text = resolve_mentions(a, s(args, "text").trim()).await;
            let r = send_formatted(a, "POST", &format!("/rest/api/3/issue/{}/comment", enc(&key)), json!({}), &["body"], &text).await?;
            crate::planner::mark_own_comment(&s(&r, "id"));
            json!({ "ok": true, "comment_id": r["id"] })
        }
        "jira_transition" => {
            let want = s(args, "transition").to_lowercase();
            let r = req(a, "GET", &format!("/rest/api/3/issue/{}/transitions", enc(&key)), None).await?;
            let all = r["transitions"].as_array().cloned().unwrap_or_default();
            let t = all.iter().find(|t| s(t, "id") == want || s(t, "name").to_lowercase() == want || s(&t["to"], "name").to_lowercase() == want)
                .ok_or_else(|| anyhow::anyhow!("No transition \"{want}\". Possible: {}", all.iter().map(|t| format!("{} -> {}", s(t, "name"), s(&t["to"], "name"))).collect::<Vec<_>>().join(", ")))?;
            req(a, "POST", &format!("/rest/api/3/issue/{}/transitions", enc(&key)), Some(json!({ "transition": { "id": t["id"] } }))).await?;
            json!({ "ok": true, "status": t["to"]["name"] })
        }
        "jira_create_issue" => {
            let mut f = json!({ "project": { "key": s(args, "project") }, "summary": s(args, "summary"),
                                "issuetype": { "name": os(args, "issue_type").unwrap_or("Task".into()) } });
            let desc = match os(args, "description") { Some(d) => Some(resolve_mentions(a, &d).await), None => None };
            if args["labels"].is_array() { f["labels"] = args["labels"].clone(); }
            if b(args, "assign_to_me") { f["assignee"] = json!({ "accountId": s(a, "account_id") }); }
            let r = match &desc {
                Some(d) => send_formatted(a, "POST", "/rest/api/3/issue", json!({ "fields": f }), &["fields", "description"], d).await?,
                None => req(a, "POST", "/rest/api/3/issue", Some(json!({ "fields": f }))).await?,
            };
            json!({ "ok": true, "key": r["key"], "url": format!("{}/browse/{}", s(a, "site_url"), s(&r, "key")) })
        }
        "jira_update_issue" => {
            let mut f = json!({});
            if let Some(x) = os(args, "summary") { f["summary"] = json!(x); }
            let desc = match os(args, "description") { Some(d) => Some(resolve_mentions(a, &d).await), None => None };
            if args["labels"].is_array() { f["labels"] = args["labels"].clone(); }
            match s(args, "assignee").to_lowercase().as_str() {
                "me" => f["assignee"] = json!({ "accountId": s(a, "account_id") }),
                "none" => f["assignee"] = Value::Null,
                _ => {}
            }
            if desc.is_none() && f.as_object().map(|o| o.is_empty()).unwrap_or(true) { anyhow::bail!("Nothing to change"); }
            let path = format!("/rest/api/3/issue/{}", enc(&key));
            match &desc {
                Some(d) => send_formatted(a, "PUT", &path, json!({ "fields": f }), &["fields", "description"], d).await?,
                None => req(a, "PUT", &path, Some(json!({ "fields": f }))).await?,
            };
            json!({ "ok": true })
        }
        "confluence_create_page" => {
            let space = s(args, "space");
            let space_id = if space.chars().all(|c| c.is_ascii_digit()) { space.clone() } else {
                let r = req(a, "GET", &format!("/wiki/api/v2/spaces?keys={}", enc(&space)), None).await?;
                r["results"][0]["id"].as_str().map(String::from).ok_or_else(|| anyhow::anyhow!("Space {space} not found"))?
            };
            let mut body = json!({ "spaceId": space_id, "status": "current", "title": s(args, "title"),
                                   "body": { "representation": "storage", "value": md::storage(&s(args, "body")) } });
            if let Some(p) = os(args, "parent_id") { body["parentId"] = json!(p); }
            let r = req(a, "POST", "/wiki/api/v2/pages", Some(body)).await?;
            json!({ "ok": true, "id": r["id"], "url": format!("{}/wiki{}", s(a, "site_url"), s(&r["_links"], "webui")) })
        }
        "confluence_update_page" => {
            let id = s(args, "page_id");
            let cur = req(a, "GET", &format!("/wiki/api/v2/pages/{}?body-format=storage", enc(&id)), None).await?;
            let old = cur["body"]["storage"]["value"].as_str().unwrap_or("").to_string();
            let value = match os(args, "body") { Some(t) if b(args, "append") => format!("{old}{}", md::storage(&t)), Some(t) => md::storage(&t), None => old };
            let next = cur["version"]["number"].as_i64().unwrap_or(1) + 1;
            req(a, "PUT", &format!("/wiki/api/v2/pages/{}", enc(&id)), Some(json!({ "id": id, "status": "current",
                "title": os(args, "title").unwrap_or(s(&cur, "title")), "body": { "representation": "storage", "value": value },
                "version": { "number": next } }))).await?;
            json!({ "ok": true, "version": next })
        }
        "confluence_add_comment" => {
            let r = req(a, "POST", "/wiki/api/v2/footer-comments", Some(json!({ "pageId": s(args, "page_id"),
                "body": { "representation": "storage", "value": md::storage(s(args, "text").trim()) } }))).await?;
            json!({ "ok": true, "id": r["id"] })
        }
        _ => anyhow::bail!("Unknown tool {name}"),
    })
}

/// How long the agent CLIs may wait for one tool call: push_ticket can sit through the checks of several repos.
pub const TOOL_LIMIT_MS: u64 = 3 * 60 * 60 * 1000;

/// Config the agent CLIs use to start this server, plus a prompt note. None when no Atlassian account applies.
pub fn setup(ids: Option<&[String]>, scope: &str) -> Option<(PathBuf, String)> {
    let accs: Vec<Value> = atlassian::list().into_iter().filter(|a| ids.map(|i| i.contains(&s(a, "id"))).unwrap_or(true)).collect();
    // Without an Atlassian account a ticket still has its pull request and push tools.
    if accs.is_empty() && crate::planner::ticket_of_thread(scope).is_none() { return None; }
    let exe = std::env::current_exe().ok()?.to_string_lossy().to_string();
    #[cfg(test)]
    let exe = std::env::var("AGENTDECK_TEST_EXE").unwrap_or(exe);
    let env = json!({ "AGENTDECK_MCP": "1", "AGENTDECK_HOME": db::data_dir().to_string_lossy(), "AGENTDECK_THREAD": scope,
                      "AGENTDECK_MCP_ACCOUNTS": if accs.is_empty() { "none".to_string() } else { accs.iter().map(|a| s(a, "id")).collect::<Vec<_>>().join(",") } });
    let dir = db::data_dir().join("mcp");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(format!("{}.json", slugify(scope, 60)));
    std::fs::write(&path, json!({ "mcpServers": { "agentdeck": { "type": "stdio", "command": exe, "args": [], "env": env, "timeout": TOOL_LIMIT_MS } } }).to_string()).ok()?;
    let note = format!("<atlassian>\nYou can read Jira and Confluence through the `agentdeck` MCP tools for: {}. Use them for anything about tickets, tasks or docs: search and read (jira_search, jira_get_issue, confluence_search, confluence_get_page, confluence_my_tasks) and write (jira_add_comment, jira_transition, jira_create_issue, jira_update_issue, confluence_create_page, confluence_update_page, confluence_add_comment). To tag someone in Jira write @[Their Name] (jira_find_user finds people); never paste an account id as text. In a ticket's thread, list_pull_requests, get_pull_request and update_pull_request read and edit its pull requests, and push_ticket pushes and opens a new PR when the old one was merged. Don't look for other Jira CLIs, Bitbucket APIs or ask for tokens. Only write to Jira or Confluence when the user asked for that change.\n</atlassian>",
        accs.iter().map(|a| format!("{} ({}, signed in as {})", s(a, "label"), s(a, "site_url"), os(a, "display_name").unwrap_or(s(a, "email")))).collect::<Vec<_>>().join("; "));
    Some((path, note))
}
