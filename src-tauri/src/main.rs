#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // git runs this same executable as its credential helper (GIT_ASKPASS); answer and exit before any UI starts.
    if agentdeck_lib::handle_askpass() {
        return;
    }
    if agentdeck_lib::handle_guard() {
        return;
    }
    // Agents start this executable as their Jira/Confluence tool server.
    if agentdeck_lib::handle_mcp() {
        return;
    }
    agentdeck_lib::run()
}
