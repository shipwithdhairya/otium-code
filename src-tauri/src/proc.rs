//! Process helpers: resolve executables on PATH (incl. Windows .cmd shims), spawn hidden, capture, kill trees.
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncWriteExt;

/// Env edits: Some(v) sets, None removes.
pub type EnvEdits = Vec<(String, Option<String>)>;

pub fn resolve(cmd: &str) -> PathBuf {
    let p = Path::new(cmd);
    if p.components().count() > 1 || p.is_absolute() {
        return p.to_path_buf();
    }
    let exts: Vec<String> = if cfg!(windows) {
        std::env::var("PATHEXT").unwrap_or(".EXE;.CMD;.BAT;.COM".into()).split(';').map(|e| e.to_lowercase()).collect()
    } else {
        vec![String::new()]
    };
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            if cfg!(windows) {
                if Path::new(cmd).extension().is_some() && dir.join(cmd).is_file() { return dir.join(cmd); }
                for e in &exts {
                    let c = dir.join(format!("{cmd}{e}"));
                    if c.is_file() { return c; }
                }
            } else if dir.join(cmd).is_file() {
                return dir.join(cmd);
            }
        }
    }
    p.to_path_buf()
}

pub fn command(exe: &str, args: &[String], env: &EnvEdits, cwd: Option<&Path>) -> tokio::process::Command {
    let mut c = tokio::process::Command::new(resolve(exe));
    c.args(args);
    for (k, v) in env {
        match v { Some(v) => { c.env(k, v); } None => { c.env_remove(k); } }
    }
    if let Some(d) = cwd { c.current_dir(d); }
    #[cfg(windows)]
    {
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c.kill_on_drop(true);
    c
}

pub struct Captured { pub code: i32, pub out: String, pub err: String }

pub async fn capture(exe: &str, args: &[String], env: &EnvEdits, cwd: Option<&Path>, stdin: Option<String>, timeout_s: u64) -> Captured {
    let mut c = command(exe, args, env, cwd);
    c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = match c.spawn() {
        Ok(ch) => ch,
        Err(e) => return Captured { code: -1, out: String::new(), err: format!("Failed to start {exe}: {e}") },
    };
    if let Some(mut si) = child.stdin.take() {
        if let Some(s) = stdin { let _ = si.write_all(s.as_bytes()).await; }
        drop(si);
    }
    match tokio::time::timeout(Duration::from_secs(timeout_s), child.wait_with_output()).await {
        Ok(Ok(o)) => Captured { code: o.status.code().unwrap_or(-1), out: String::from_utf8_lossy(&o.stdout).to_string(), err: String::from_utf8_lossy(&o.stderr).to_string() },
        Ok(Err(e)) => Captured { code: -1, out: String::new(), err: e.to_string() },
        Err(_) => Captured { code: -1, out: String::new(), err: format!("{exe} timed out") },
    }
}

/// Everything a process starts, held together so it all stops when this is dropped. `kill_tree` follows parent links, and
/// those break in the shells git runs hooks with, which left test runs going after git was stopped.
#[cfg(windows)]
struct Group(windows_sys::Win32::Foundation::HANDLE);
#[cfg(windows)]
unsafe impl Send for Group {}
#[cfg(windows)]
unsafe impl Sync for Group {}
#[cfg(windows)]
impl Group {
    fn of(child: &tokio::process::Child) -> Option<Group> {
        use windows_sys::Win32::System::JobObjects::*;
        let h = child.raw_handle()?;
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() { return None; }
            let g = Group(job);
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let set = SetInformationJobObject(job, JobObjectExtendedLimitInformation, &info as *const _ as *const _, std::mem::size_of_val(&info) as u32);
            (set != 0 && AssignProcessToJobObject(job, h as _) != 0).then_some(g)
        }
    }
}
#[cfg(windows)]
impl Drop for Group {
    fn drop(&mut self) { unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0); } }
}

/// Run a long command, calling `tick` with everything it has printed so far every few seconds. None when it was still
/// running after `timeout` (time the PC sleeps doesn't count), or `after_sleep` after the PC woke up, for a command whose
/// connection doesn't outlive that. Then, or when the caller stops waiting (drops this), it and everything it started is stopped.
pub async fn watch(exe: &str, args: &[String], env: &EnvEdits, cwd: &Path, timeout: Duration, after_sleep: Option<Duration>, mut tick: impl FnMut(Duration, &str)) -> (Option<i32>, String) {
    use tokio::io::{AsyncRead, AsyncReadExt};
    let mut c = command(exe, args, env, Some(cwd));
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = match c.spawn() { Ok(ch) => ch, Err(e) => return (Some(-1), format!("Failed to start {exe}: {e}")) };
    #[cfg(windows)]
    let group = Group::of(&child);
    let buf = std::sync::Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
    let read = |mut r: Box<dyn AsyncRead + Unpin + Send>| {
        let buf = buf.clone();
        tokio::spawn(async move {
            let mut b = [0u8; 8192];
            while let Ok(n) = r.read(&mut b).await { if n == 0 { break; } buf.lock().unwrap().extend_from_slice(&b[..n]); }
        })
    };
    let mut readers = vec![];
    if let Some(o) = child.stdout.take() { readers.push(read(Box::new(o))); }
    if let Some(e) = child.stderr.take() { readers.push(read(Box::new(e))); }
    let text = || String::from_utf8_lossy(&buf.lock().unwrap()).to_string();
    let (t0, asleep) = (crate::awake::clock(), crate::awake::asleep());
    let elapsed = || crate::awake::clock().saturating_sub(t0);
    let mut woke = None;
    let code = loop {
        let mut left = timeout.saturating_sub(elapsed());
        if let Some(d) = after_sleep.filter(|_| crate::awake::slept(asleep)) { left = left.min((*woke.get_or_insert(elapsed()) + d).saturating_sub(elapsed())); }
        if left.is_zero() { break None; }
        match tokio::time::timeout(left.min(Duration::from_secs(5)), child.wait()).await {
            Ok(st) => break Some(st.ok().and_then(|x| x.code()).unwrap_or(-1)),
            Err(_) => tick(elapsed(), &text()),
        }
    };
    if code.is_none() {
        #[cfg(windows)]
        drop(group);
        let _ = child.start_kill();
        let _ = tokio::time::timeout(Duration::from_secs(10), child.wait()).await;
    }
    for r in readers { let _ = tokio::time::timeout(Duration::from_secs(5), r).await; }
    (code, text())
}

pub fn kill_tree(pid: u32) {
    #[cfg(windows)]
    {
        let mut c = std::process::Command::new("taskkill");
        c.args(["/pid", &pid.to_string(), "/T", "/F"]);
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
        let _ = c.status();
    }
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("kill").args(["-TERM", &pid.to_string()]).status();
    }
}
