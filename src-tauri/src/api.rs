//! One IPC command, `api(method, path, body)`, routed like the REST API the UI was written against.
//! There is no network listener: only this app's own window can call it.
use crate::{accounts, atlassian, bus, cloud, db, git, pipelines, planner, poller, threads};
use crate::util::*;
use serde_json::{json, Value};

const SETTINGS: &[&str] = &["claude_path", "codex_path", "poll_seconds", "default_limit_minutes", "chat_auto_fallback", "jira_comment_updates", "default_cwd", "usage_threshold", "max_parallel_jobs", "theme", "summary_hour", "clean_env", "env_allow", "codex_network", "skill_guard", "setup_done", "secrets_lost"];

fn ok() -> Value { json!({ "ok": true }) }

pub async fn route(method: &str, path: &str, body: Value) -> R<Value> {
    let seg: Vec<&str> = path.trim_matches('/').split('/').collect();
    let seg: Vec<String> = seg.iter().map(|x| urlencoding::decode(x).map(|c| c.to_string()).unwrap_or(x.to_string())).collect();
    let sg: Vec<&str> = seg.iter().map(|x| x.as_str()).collect();
    let atl = |id: &str| atlassian::must(id);
    let out = answer(method, &sg, &body, atl).await?;
    if method != "GET" { crate::audit::request(method, &sg, &body); }
    Ok(out)
}

async fn answer(method: &str, sg: &[&str], body: &Value, atl: impl Fn(&str) -> R<Value>) -> R<Value> {
    Ok(match (method, sg) {
        // settings / info
        ("GET", ["settings"]) => Value::Object(SETTINGS.iter().map(|k| (k.to_string(), json!(db::get_setting(k, "")))).collect()),
        ("PUT", ["settings"]) => { for k in SETTINGS { if has(body, k) { db::set_setting(k, &s(body, k)); } } bus::invalidate("settings"); ok() }
        ("POST", ["codex", id]) => crate::codex::info(&accounts::get(id).filter(|a| s(a, "provider") == "codex").ok_or_else(|| anyhow::anyhow!("Codex account not found"))?, &s(body, "cwd")).await?,
        ("GET", ["skills"]) => crate::skills::view(),
        ("POST", ["skills", "scan"]) => crate::skills::vet(&s(body, "source")).await?,
        ("DELETE", ["skills", "scan", id]) => { crate::skills::forget_scan(id)?; ok() }
        ("POST", ["skills", "install"]) => { let i = body.clone(); tokio::task::spawn_blocking(move || crate::skills::install(&i)).await?? }
        ("DELETE", ["skills", "install", id]) => { crate::skills::uninstall(id)?; ok() }
        ("POST", ["skills", "check"]) => { crate::skills::check_all().await?; ok() }
        ("POST", ["skills", "review"]) => crate::skills::review(body).await?,
        ("POST", ["skills", "decide"]) => { crate::skills::decide(body)?; ok() }
        ("GET", ["setup"]) => crate::support::setup().await,
        ("POST", ["audit"]) => crate::audit::list(body),
        ("POST", ["audit", "export"]) => crate::audit::export(&s(body, "path"))?,
        ("GET", ["backups"]) => json!(crate::support::backups()),
        ("POST", ["backups"]) => { let n = tokio::task::spawn_blocking(|| crate::support::backup("manual")).await??; json!({ "name": n }) }
        ("POST", ["backups", "restore"]) => {
            if db::get("SELECT 1 AS x FROM jobs WHERE status = 'running'", &[]).is_some() { anyhow::bail!("An agent is working. Restore when it has finished."); }
            crate::support::restore_next(&s(body, "name"))?;
            crate::audit::add("You", "Restored a backup", &s(body, "name"), "");
            if let Some(app) = bus::app() { app.restart(); }
            ok()
        }
        ("GET", ["report"]) => json!({ "text": crate::support::report().await }),
        ("POST", ["report"]) => { std::fs::write(s(body, "path"), s(body, "text"))?; ok() }
        ("GET", ["update"]) => crate::support::check_update().await?,
        ("POST", ["update"]) => { crate::support::install_update().await?; ok() }
        ("GET", ["logs"]) => json!(bus::logs()),
        ("GET", ["info"]) => json!({ "dataDir": db::data_dir().to_string_lossy(), "platform": std::env::consts::OS, "poll": poller::status(), "version": env!("CARGO_PKG_VERSION"), "personal": cfg!(feature = "personal") }),

        // AI accounts
        ("GET", ["ai-accounts"]) => json!(accounts::list().iter().map(accounts::public).collect::<Vec<_>>()),
        ("POST", ["ai-accounts"]) => accounts::create(body)?,
        ("PUT", ["ai-accounts", id]) => { accounts::update(id, body)?; ok() }
        ("DELETE", ["ai-accounts", id]) => { accounts::delete(id); ok() }
        ("GET", ["ai-accounts", id, "status"]) => accounts::status(id).await?,
        ("POST", ["ai-accounts", id, "login"]) => accounts::launch_login(id)?,
        ("POST", ["ai-accounts", "usage"]) => { crate::usage::refresh_all().await; ok() }
        ("POST", ["ai-accounts", id, "limit"]) => {
            let m = i(body, "minutes");
            accounts::set_limited(id, if m > 0 { Some(now() + m * 60_000) } else { None });
            ok()
        }

        // Atlassian
        ("GET", ["atlassian"]) => json!(atlassian::list().iter().map(atlassian::public).collect::<Vec<_>>()),
        ("POST", ["atlassian"]) => atlassian::create(body).await?,
        ("PUT", ["atlassian", id]) => { atlassian::update(id, body).await?; ok() }
        ("DELETE", ["atlassian", id]) => { atlassian::delete(id); ok() }
        ("POST", ["atlassian", id, "test"]) => {
            let me = atlassian::refresh_identity(id).await?;
            bus::invalidate("accounts");
            json!({ "ok": true, "detail": format!("{} ({})", s(&me, "displayName"), os(&me, "emailAddress").unwrap_or(s(&me, "accountId"))) })
        }
        ("POST", ["atlassian", id, "jira", "search"]) => atlassian::search_issues(&atl(id)?, &s(body, "jql"), oi(body, "maxResults").unwrap_or(50), os(body, "nextPageToken")).await?,
        ("GET", ["atlassian", id, "jira", "issue", key]) => atlassian::get_issue(&atl(id)?, key).await?,
        ("POST", ["atlassian", id, "jira", "issue", key, "comment"]) => atlassian::add_issue_comment(&atl(id)?, key, &s(body, "text"), None).await?,
        ("GET", ["atlassian", id, "confluence", "spaces"]) => atlassian::list_spaces(&atl(id)?).await?,
        ("POST", ["atlassian", id, "confluence", "search"]) => atlassian::search_confluence(&atl(id)?, &s(body, "cql"), oi(body, "start").unwrap_or(0), oi(body, "limit").unwrap_or(40)).await?,
        ("GET", ["atlassian", id, "jira", "attachment", att]) => atlassian::attachment_preview(&atl(id)?, att, false).await?,
        ("GET", ["atlassian", id, "jira", "attachment", att, "thumbnail"]) => atlassian::attachment_preview(&atl(id)?, att, true).await?,
        ("POST", ["atlassian", id, "jira", "attachment", att, "open"]) => atlassian::open_attachment(&atl(id)?, att, &s(body, "filename")).await?,
        ("POST", ["atlassian", id, "asset"]) => atlassian::asset_preview(&atl(id)?, &s(body, "url")).await?,
        ("POST", ["atlassian", id, "asset", "open"]) => atlassian::open_asset(&atl(id)?, &s(body, "url"), &s(body, "filename"), &s(body, "key")).await?,
        ("POST", ["atlassian", id, "resolve"]) => atlassian::resolve_link(&atl(id)?, &s(body, "url")).await?,
        ("POST", ["atlassian", id, "jira", "count"]) => atlassian::count_issues(&atl(id)?, &s(body, "jql")).await?,
        ("GET", ["atlassian", id, "confluence", "page", page]) => atlassian::get_page(&atl(id)?, page).await?,
        ("GET", ["atlassian", id, "confluence", "tasks"]) => json!(atlassian::my_confluence_tasks(&atl(id)?).await?),

        // Git + repos
        ("GET", ["git-accounts"]) => json!(git::list_accounts().iter().map(git::public).collect::<Vec<_>>()),
        ("POST", ["git-accounts"]) => git::create_account(body),
        ("PUT", ["git-accounts", id]) => { git::update_account(id, body)?; ok() }
        ("DELETE", ["git-accounts", id]) => { git::delete_account(id); ok() }
        ("POST", ["git-accounts", id, "test"]) => json!({ "ok": true, "detail": git::test_account(id).await? }),
        ("GET", ["git-accounts", id, "repos"]) => git::list_remote_repos(id).await?,
        ("GET", ["repos"]) => json!(git::list_repos()),
        ("GET", ["repos", id, "branches"]) => json!(git::branches(&git::get_repo(id).ok_or_else(|| anyhow::anyhow!("Repo not found"))?).await?),
        ("POST", ["repos"]) => git::create_repo(body),
        ("PUT", ["repos", id]) => { git::update_repo(id, body)?; ok() }
        ("PUT", ["repos", id, "clouds"]) => { git::update_repo(id, &json!({ "cloud_ids": body["cloud_ids"] }))?; ok() }
        ("DELETE", ["repos", id]) => { git::delete_repo(id); ok() }
        ("POST", ["repos", id, "clone"]) => json!({ "ok": true, "detail": git::clone_repo(id).await? }),

        // Cloud
        ("GET", ["cloud-accounts"]) => json!(cloud::list().iter().map(cloud::public).collect::<Vec<_>>()),
        ("POST", ["cloud-accounts"]) => cloud::create(body),
        ("PUT", ["cloud-accounts", id]) => { cloud::update(id, body)?; ok() }
        ("DELETE", ["cloud-accounts", id]) => { cloud::delete(id); ok() }
        ("POST", ["cloud-accounts", id, "test"]) => json!({ "ok": true, "detail": cloud::test(id).await? }),
        ("GET", ["aws-profiles"]) => cloud::local_aws_profiles(),

        // Rules + graph
        ("GET", ["graph"]) => pipelines::graph(),
        ("GET", ["projects", id, "graph"]) => pipelines::project_graph(id)?,
        ("POST", ["repos", "from-folder"]) => git::repo_from_folder(&s(body, "path")).await?,
        ("PUT", ["graph", "layout"]) => { pipelines::save_layout(&body["positions"]); ok() }
        ("POST", ["graph", "connect"]) => { pipelines::connect(&s(body, "source"), &s(body, "target"))?; ok() }
        ("POST", ["graph", "disconnect"]) => { pipelines::disconnect(&s(body, "source"), &s(body, "target")); ok() }
        ("GET", ["pipelines"]) => json!(pipelines::list().iter().map(pipelines::public).collect::<Vec<_>>()),
        ("POST", ["pipelines"]) => pipelines::create(body),
        ("PUT", ["pipelines", id]) => pipelines::update(id, body)?,
        ("DELETE", ["pipelines", id]) => { pipelines::delete(id); ok() }

        // Threads
        ("GET", ["threads"]) => json!(threads::list()),
        ("POST", ["threads"]) => threads::create(body),
        ("PUT", ["threads", id]) => { threads::update(id, body)?; ok() }
        ("DELETE", ["threads", id]) => { threads::delete(id); ok() }
        ("GET", ["threads", id, "messages"]) => json!(threads::messages(id)),
        ("POST", ["threads", id, "send"]) => {
            let (tid, text) = (id.to_string(), s(body, "text"));
            // Fire and forget: progress streams to the window as events.
            tauri::async_runtime::spawn(async move {
                threads::interrupt(&tid).await; // a message sent mid-turn interrupts the agent, then goes next
                if let Err(e) = threads::send(&tid, &text, threads::SendOpts::default()).await {
                    threads::add_message(&tid, "error", "text", json!({ "text": e.to_string() }), None);
                }
            });
            ok()
        }
        ("POST", ["threads", id, "cancel"]) => { threads::cancel(id); ok() }
        ("POST", ["threads", id, "clear"]) => { threads::clear_session(id); ok() }
        ("GET", ["commands"]) => serde_json::from_str(&db::get_setting("claude_commands", "[]")).unwrap_or(json!([])),

        // Planner
        ("GET", ["jobs"]) => planner::list(),
        ("GET", ["prs"]) => crate::prs::list(),
        ("GET", ["prs", "problems"]) => json!(crate::prs::problems()),
        ("GET", ["prs", "unread"]) => json!({ "unread": crate::prs::unread_total() }),
        ("POST", ["prs", "comments"]) => crate::prs::comments(&s(body, "key")).await?,
        ("POST", ["prs", "read"]) => { crate::prs::mark_read(os(body, "key")); ok() }
        ("POST", ["prs", "refresh"]) => { crate::poller::refresh_prs().await; ok() }
        ("GET", ["comments"]) => crate::inbox::list(),
        ("GET", ["comments", "count"]) => json!({ "count": crate::inbox::count() }),
        ("POST", ["comments", "undo"]) => crate::inbox::undo()?,
        ("POST", ["comments", id, what]) => { crate::inbox::decide(id, what)?; ok() }
        ("POST", ["jobs", "history"]) => planner::history(body),
        ("POST", ["jobs", "history", "clear"]) => json!({ "removed": planner::clear_history(body) }),
        ("DELETE", ["logs"]) => { bus::clear_logs(); ok() }
        ("POST", ["jobs", "reorder"]) => { planner::reorder(&body["ids"]); ok() }
        ("POST", ["jobs", "pause"]) => { planner::set_paused(b(body, "paused")); ok() }
        ("POST", ["jobs", "at-once"]) => { planner::set_at_once(oi(body, "n").unwrap_or(1)); ok() }
        ("POST", ["jobs", "sort"]) => { planner::sort_by_priority(); ok() }
        ("POST", ["jobs", "merge"]) => planner::enqueue_merge(&s(body, "pipeline_id"), &s(body, "issue_key"), os(body, "from").filter(|x| !x.trim().is_empty()))?,
        ("GET", ["tickets", pid, issue, "screenshots", file]) => crate::proof::screenshot(pid, issue, file)?,
        ("GET", ["results", days]) => crate::stats::results(days.parse().unwrap_or(30)),
        ("GET", ["summary", since]) => crate::stats::summary(since.parse().unwrap_or(0)),
        ("GET", ["tickets", pid, issue, "changes"]) => crate::changes::view(pid, issue).await?,
        ("POST", ["tickets", pid, issue, "patch"]) => crate::changes::patch(pid, issue, body).await?,
        ("POST", ["tickets", pid, issue, "comments"]) => crate::changes::add_comment(pid, issue, body)?,
        ("POST", ["review-comments", id, "choose"]) => { crate::changes::choose_comment(id, b(body, "on")); ok() }
        ("DELETE", ["review-comments", id]) => { crate::changes::delete_comment(id); ok() }
        ("POST", ["tickets", pid, issue, "feedback"]) => crate::changes::send(pid, issue)?,
        ("POST", ["tickets", pid, issue, "approve"]) => { crate::changes::approve(pid, issue, &body["trees"]).await?; ok() }
        ("GET", ["tickets", pid, issue, "branches"]) => planner::ticket_branches(pid, issue).await?,
        ("POST", ["jobs", "manual"]) => planner::enqueue_manual(&s(body, "pipeline_id"), &s(body, "issue_key")).await?,
        ("POST", ["jobs", id, "base"]) => { planner::set_base(id, os(body, "base_branch"))?; ok() }
        ("POST", ["jobs", id, act]) => { planner::action(id, act)?; ok() }
        ("POST", ["poll"]) => { poller::poll_all().await; poller::status() }
        ("GET", ["work-items"]) => json!(planner::work_items()),

        _ => anyhow::bail!("Unknown route {method} /{}", sg.join("/")),
    })
}
