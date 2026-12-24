//! Pushes live updates to the window as Tauri events ("bus"), plus the activity log (kept in the database, so a
//! problem can still be looked at after a restart; the newest 2000 lines are kept).
use once_cell::sync::{Lazy, OnceCell};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter};

static APP: OnceCell<AppHandle> = OnceCell::new();
static LOGS: Lazy<Mutex<VecDeque<Value>>> = Lazy::new(|| Mutex::new(VecDeque::new()));

pub fn init(app: AppHandle) {
    let _ = APP.set(app);
}

pub fn app() -> Option<AppHandle> { APP.get().cloned() }

pub fn emit(v: Value) {
    if let Some(app) = APP.get() {
        let _ = app.emit("bus", v);
    }
}

/// A message in the window, and a Windows notification when it isn't in front.
pub fn notify(title: &str, text: &str, page: &str) { emit(serde_json::json!({ "type": "notify", "title": title, "text": text, "page": page })); }
pub fn invalidate(topic: &str) {
    emit(json!({ "type": "invalidate", "topic": topic }));
}

pub fn log(level: &str, text: impl Into<String>) {
    let text = crate::util::plain(&text.into());
    let e = json!({ "type": "log", "level": level, "text": text, "at": crate::util::now() });
    eprintln!("[{level}] {text}");
    if crate::db::ready() {
        let (_, id) = crate::db::run("INSERT INTO logs(at, level, text) VALUES(?1, ?2, ?3)", &[&crate::util::now(), &level, &text]);
        if id % 200 == 0 { crate::db::run("DELETE FROM logs WHERE id <= ?1", &[&(id - 2000)]); }
    } else {
        let mut l = LOGS.lock().unwrap();
        l.push_back(e.clone());
        while l.len() > 300 { l.pop_front(); }
    }
    emit(e);
}

pub fn clear_logs() { LOGS.lock().unwrap().clear(); if crate::db::ready() { crate::db::run("DELETE FROM logs", &[]); } }

/// The newest 300 lines, oldest first.
pub fn logs() -> Vec<Value> {
    let mut v: Vec<Value> = LOGS.lock().unwrap().iter().cloned().collect();
    if crate::db::ready() {
        let mut rows = crate::db::all("SELECT at, level, text FROM logs ORDER BY id DESC LIMIT 300", &[]);
        rows.reverse();
        v.extend(rows.into_iter().map(|r| json!({ "type": "log", "level": r["level"], "text": r["text"], "at": r["at"] })));
    }
    v
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore] // opens a database: run with AGENTDECK_HOME set to a scratch folder
    fn log_lines_are_kept_in_the_database() {
        crate::db::init(std::path::PathBuf::from(std::env::var("AGENTDECK_HOME").expect("set AGENTDECK_HOME"))).unwrap();
        super::log("warn", "first");
        super::log("info", "second");
        let l = super::logs();
        assert_eq!(l.iter().map(|x| x["text"].as_str().unwrap()).collect::<Vec<_>>(), ["first", "second"]);
        assert_eq!(l[0]["level"], "warn");
        super::clear_logs();
        assert!(super::logs().is_empty());
    }
}
