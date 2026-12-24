//! graphify code graphs: point agents at an existing graph so they navigate code without reading files wholesale,
//! and keep graphs built/fresh in the background. Code-only (AST) builds via `graphify update`; never the LLM pipeline.
use crate::{bus, proc};
use once_cell::sync::Lazy;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const STALE_MS: u128 = 24 * 3600 * 1000;
static BUILDING: Lazy<Mutex<HashSet<PathBuf>>> = Lazy::new(|| Mutex::new(HashSet::new()));

fn graph_in(dir: &Path) -> Option<PathBuf> {
    let g = dir.join("graphify-out").join("graph.json");
    g.is_file().then_some(g)
}

fn graphify() -> Option<PathBuf> {
    let p = proc::resolve("graphify");
    p.is_file().then_some(p)
}

/// The workspace graph for `cwd`: the folder that holds the repo checkouts (e.g. D:\code\shop, the parent of `repo`), else the
/// outermost graph within 3 levels above `cwd`. Per-repo and worktree graphs are deliberately not used.
pub fn find(cwd: &Path, repo: Option<&Path>) -> Option<PathBuf> {
    repo.and_then(|r| r.parent()).and_then(graph_in)
        .or_else(|| cwd.ancestors().take(4).collect::<Vec<_>>().into_iter().rev().find_map(graph_in))
}

/// Where the workspace graph lives for a repo checkout: the folder holding the checkouts.
pub fn workspace_of(repo: &Path) -> Option<PathBuf> { repo.parent().map(Path::to_path_buf) }

/// Worktree copies and old outputs stay out of the graph (only the main checkouts are indexed).
fn ensure_ignore(root: &Path) {
    let f = root.join(".graphifyignore");
    if !f.exists() { let _ = std::fs::write(&f, "# duplicate worktree copies\nwt-*/\n**/.worktrees/\n.claude/worktrees/\n# previous graph outputs\n**/graphify-out/\n"); }
}

fn age_ms(p: &Path) -> u128 {
    p.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).map(|d| d.as_millis()).unwrap_or(u128::MAX)
}

/// Keep graphify-out out of commits without touching tracked files: a local-only exclude in .git/info/exclude.
async fn exclude_locally(root: &Path) {
    let out = proc::capture("git", &["rev-parse".into(), "--git-common-dir".into()], &vec![], Some(root), None, 30).await;
    if out.code != 0 { return; }
    let common = PathBuf::from(out.out.trim());
    let common = if common.is_absolute() { common } else { root.join(common) };
    let file = common.join("info").join("exclude");
    let cur = std::fs::read_to_string(&file).unwrap_or_default();
    if cur.lines().any(|l| l.trim() == "graphify-out/" || l.trim() == "graphify-out") { return; }
    let _ = std::fs::create_dir_all(file.parent().unwrap());
    let _ = std::fs::write(&file, format!("{cur}{}graphify-out/\n", if cur.is_empty() || cur.ends_with('\n') { "" } else { "\n" }));
}

fn saved_at(root: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(root.join("graphify-out").join("graph.json")).and_then(|m| m.modified()).ok()
}
/// graph.json was rewritten since `before` and is complete JSON (a crash halfway through saving leaves it cut off).
async fn saved_since(root: &Path, before: Option<std::time::SystemTime>) -> bool {
    let root = root.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let Some(now) = saved_at(&root) else { return false };
        before.map_or(true, |b| now > b)
            && std::fs::read(root.join("graphify-out").join("graph.json")).is_ok_and(|d| serde_json::from_slice::<serde_json::Map<String, serde_json::Value>>(&d).is_ok_and(|g| g.contains_key("nodes")))
    }).await.unwrap_or(false)
}

/// Build the workspace graph at `root` (code-only) if it has none, or refresh it if older than a day. Background; never blocks a turn.
pub fn ensure(root: &Path) {
    let Some(exe) = graphify() else { return };
    if !root.is_dir() { return; }
    if let Some(g) = graph_in(root) { if age_ms(&g) < STALE_MS { return; } }
    let root = root.to_path_buf();
    if !BUILDING.lock().unwrap().insert(root.clone()) { return; }
    tauri::async_runtime::spawn(async move {
        ensure_ignore(&root);
        if root.join(".git").exists() { exclude_locally(&root).await; }
        let before = saved_at(&root);
        let r = proc::capture(&exe.to_string_lossy(), &["update".to_string(), root.to_string_lossy().to_string()], &vec![], Some(&root), None, 30 * 60).await;
        if r.code == 0 { bus::log("info", format!("Code graph updated for {}", root.display())); }
        // Some graphify versions crash after saving, while printing a tip: the graph itself is new and fine.
        else if r.code > 0 && saved_since(&root, before).await { bus::log("info", format!("Code graph updated for {} (graphify exited with an error after saving it)", root.display())); }
        else { bus::log("warn", format!("graphify update failed for {}: {}", root.display(), crate::util::tail(&r.err, 300))); }
        BUILDING.lock().unwrap().remove(&root);
    });
}

pub fn note(graph: &Path) -> String {
    let g = graph.to_string_lossy();
    format!("<code_graph>
A code-only knowledge graph (built from the code's structure, no LLM) is at: {g}
Use it to find your way around before broad searches or reading many files; it saves a lot of tokens:
- graphify query \"<question>\" --budget 1500 --graph \"{g}\"
- graphify explain \"<function, class or file>\" --graph \"{g}\"
- graphify path \"A\" \"B\" --graph \"{g}\"
Then read only the files and lines it points to, and check the real code before changing anything (the graph can lag behind the latest edits).
Never read graph.json or GRAPH_REPORT.md whole. Don't run the /graphify skill or any LLM-based extraction; if you need a fresher graph, `graphify update <folder>` is code-only and allowed.
</code_graph>")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn only_a_new_complete_graph_counts_as_saved() {
        let root = std::env::temp_dir().join(format!("agentdeck-graph-test-{}", std::process::id()));
        let f = root.join("graphify-out").join("graph.json");
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        assert!(!saved_since(&root, None).await, "no file");
        std::fs::write(&f, r#"{"nodes":[],"links":[]}"#).unwrap();
        let at = saved_at(&root);
        assert!(saved_since(&root, None).await, "first build");
        assert!(!saved_since(&root, at).await, "not rewritten");
        assert!(saved_since(&root, at.map(|t| t - std::time::Duration::from_secs(5))).await, "rewritten");
        std::fs::write(&f, r#"{"nodes":[{"id":"#).unwrap();
        assert!(!saved_since(&root, None).await, "cut off");
        std::fs::remove_dir_all(&root).unwrap();
    }
}
