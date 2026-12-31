mod accounts;
mod api;
mod atlassian;
mod audit;
mod awake;
mod builds;
mod bus;
mod changes;
mod cloud;
mod codex;
mod db;
mod git;
mod guard;
mod inbox;
mod graph;
mod mcp;
mod md;
mod pipelines;
mod planner;
mod poller;
mod proc;
mod proof;
mod runner;
mod secrets;
mod skills;
mod stats;
mod support;
mod threads;
mod usage;
mod prs;
mod review;
mod util;
mod between;
mod waits;
mod warm;
#[cfg(test)]
mod e2e_tests;

use serde_json::Value;

/// The single bridge between the window and the backend.
#[tauri::command]
async fn api(method: String, path: String, body: Option<Value>) -> Result<Value, String> {
    api::route(&method, &path, body.unwrap_or(Value::Null)).await.map_err(|e| util::plain(&e.to_string()))
}

/// Returns true if this process was started by git as GIT_ASKPASS (it has already answered and should exit).
pub fn handle_askpass() -> bool {
    git::askpass_main()
}

/// Returns true if this process was started by Claude Code to check a command (and has now answered).
pub fn handle_guard() -> bool {
    guard::main()
}

/// Returns true if this process was started by an agent CLI as Otium Code's Jira/Confluence MCP server (and has now finished).
pub fn handle_mcp() -> bool {
    mcp::main()
}

pub fn run() {
    // The app under its first name uses the same data, and its early versions don't notice another copy: together they would
    // do every job twice.
    if std::env::var_os("AGENTDECK_HOME").is_none() && support::first_name_runs() {
        support::message("AgentDeck is now Otium Code, and the old app is still running.\n\nClose AgentDeck, uninstall it in Windows Settings, then start Otium Code again. Your projects, accounts and settings stay.");
        return;
    }
    let dir = std::env::var("AGENTDECK_HOME").map(std::path::PathBuf::from)
        .unwrap_or_else(|_| dirs::home_dir().unwrap_or_default().join(".agentdeck"));
    // A second copy on the same data would run every job twice: show the first one instead.
    let _lock = match support::only_one(&dir) { Ok(Some(f)) => f, Ok(None) => return, Err(e) => panic!("could not open the Otium Code data folder: {e}") };
    let restored = support::apply_restore(&dir);
    db::init(dir).expect("could not open the Otium Code database");
    if let Err(e) = restored { bus::log("error", format!("The backup couldn't be restored: {e}")); }
    secrets::init().expect("could not initialise the secret store");

    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .invoke_handler(tauri::generate_handler![api])
        .setup(|app| {
            bus::init(app.handle().clone());
            awake::watch();
            tauri::async_runtime::spawn(planner::worker());
            tauri::async_runtime::spawn(poller::worker());
            tauri::async_runtime::spawn(waits::worker());
            tauri::async_runtime::spawn(between::worker());
            tauri::async_runtime::spawn(threads::resume_worker());
            tauri::async_runtime::spawn(usage::worker());
            tauri::async_runtime::spawn(stats::morning_worker());
            tauri::async_runtime::spawn(support::backup_worker());
            tauri::async_runtime::spawn(support::update_worker());
            tauri::async_runtime::spawn(skills::worker());
            tauri::async_runtime::spawn(support::show_worker(app.handle().clone()));
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running Otium Code");
}
