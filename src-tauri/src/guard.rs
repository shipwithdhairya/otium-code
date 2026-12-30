//! A last check on the commands Claude and Codex run, as a PreToolUse hook (they start this executable with `--guard` or
//! `--guard-codex` and the command on stdin). It reads the command the way a shell would, so another spelling of a blocked command
//! (`git -C x push -f`, `rm -v -R`, `bash -c "…"`) is caught too. It is a guard rail against mistakes, not a sandbox.
use serde_json::Value;

/// In every refusal, so the activity can be recognised in the thread.
pub const SAID: &str = "This isn't allowed in any mode";

/// Set for tickets whose changes the user reviews before they are pushed: then the agent can't push by itself.
static NO_PUSH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Returns true if this process was started as the hook (it has answered and should exit; blocked commands exit with 2).
pub fn main() -> bool {
    let how = std::env::args().nth(1).unwrap_or_default();
    if how != "--guard" && how != "--guard-codex" { return false; }
    if let Some(d) = std::env::args().nth(2) { let _ = DATA.set(d); }
    if std::env::var("AGENTDECK_NO_PUSH").is_ok() { NO_PUSH.store(true, std::sync::atomic::Ordering::Relaxed); }
    let mut bytes = vec![];
    let read = std::io::Read::read_to_end(&mut std::io::stdin(), &mut bytes);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&bytes)).unwrap_or(Value::Null);
    let why = match v["tool_input"]["command"].as_str() {
        // Codex calls every shell Bash; on Windows it is PowerShell. Its file edits come as one patch.
        Some(c) if read.is_ok() && v["tool_name"] == "apply_patch" => patch_blocked(c),
        Some(c) if read.is_ok() => blocked(c, v["tool_name"] == "PowerShell" || how == "--guard-codex" && cfg!(windows)),
        _ => Some("the command couldn't be read, so it couldn't be checked".into()),
    };
    if let Some(why) = why {
        eprintln!("Blocked: {why}. {SAID}. Find another way, or leave it to the user and say so.");
        std::process::exit(2);
    }
    // Something the agent should know (see `between`) goes along with the command's result. Only Claude Code takes it here.
    if how == "--guard" { if let Some(t) = std::env::var_os("AGENTDECK_NOTICE").and_then(|f| crate::between::take_notice(std::path::Path::new(&f))) {
        println!("{}", serde_json::json!({ "hookSpecificOutput": { "hookEventName": "PreToolUse", "additionalContext": t } }));
    } }
    true
}

/// Codex's patches name the files they change. Claude's edits are held back by its own rules (see `deny_rules`).
fn patch_blocked(patch: &str) -> Option<String> {
    let files = patch.lines().filter_map(|l| ["*** Add File: ", "*** Update File: ", "*** Delete File: ", "*** Move to: "].iter().find_map(|p| l.trim_start().strip_prefix(p)));
    files.map(str::trim).find_map(|f| if is_key_file(f) { Some(format!("{f} holds sign-in data")) }
        // A repository's own .claude/skills is ordinary work: it is scanned before each run.
        else if in_skills(f) && !f.starts_with('.') { Some(UNSCANNED.into()) } else { None })
}

/// The check's command line. Claude Code runs it with Git Bash, Codex with PowerShell (which needs the & and single quotes).
pub fn command_line(codex: bool) -> Option<String> {
    let exe = std::env::current_exe().ok()?.to_string_lossy().replace('\\', "/");
    #[cfg(test)]
    let exe = std::env::var("AGENTDECK_TEST_EXE").map(|x| x.replace('\\', "/")).unwrap_or(exe);
    let data = if crate::db::ready() { crate::db::data_dir().to_string_lossy().replace('\\', "/") } else { String::new() };
    let one = |x: &str| if codex { format!("'{}'", x.replace('\'', "''")) } else { format!("\"{x}\"") };
    Some(format!("{}{} {}{}", if codex { "& " } else { "" }, one(&exe), if codex { "--guard-codex" } else { "--guard" }, if data.is_empty() { data } else { format!(" {}", one(&data)) }))
}

/// The command split into simple commands (at ; & | newlines and brackets), each into words with quotes removed.
/// Commands inside "$(…)" and "`…`" are included. `win`: PowerShell or cmd, where a backslash is just part of a path.
fn commands(text: &str, win: bool) -> Vec<Vec<String>> {
    let (mut out, mut words, mut word, mut open, mut quote) = (vec![], vec![], String::new(), false, None::<char>);
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        if let Some(q) = quote {
            if c == q { quote = None; }
            else if c == '\\' && q == '"' && matches!(it.peek(), Some('"' | '\\' | '$' | '`')) { word.push(it.next().unwrap()); }
            else if q == '"' && c == '$' && it.peek() == Some(&'(') {
                it.next();
                let (mut inner, mut deep) = (String::new(), 1);
                for c in it.by_ref() {
                    match c { '(' => deep += 1, ')' => deep -= 1, _ => {} }
                    if deep == 0 { break; }
                    inner.push(c);
                }
                out.extend(commands(&inner, win));
            }
            else if q == '"' && c == '`' && !win { out.extend(commands(&it.by_ref().take_while(|c| *c != '`').collect::<String>(), win)); }
            else { word.push(c); }
            continue;
        }
        match c {
            '\'' | '"' => { quote = Some(c); open = true; }
            // A backslash escapes the next character, except in Windows paths (C:\x), where it stays.
            '\\' if matches!(it.peek(), Some('\n')) => { it.next(); }
            '\\' if !win && it.peek().is_some() => { word.push(it.next().unwrap()); }
            '\\' if matches!(it.peek(), Some(' ' | '"' | '\'' | '\\')) => { word.push(it.next().unwrap()); }
            ';' | '&' | '|' | '\n' | '(' | ')' | '{' | '}' | '`' => {
                if open || !word.is_empty() { words.push(std::mem::take(&mut word)); open = false; }
                if !words.is_empty() { out.push(std::mem::take(&mut words)); }
            }
            c if c.is_whitespace() => if open || !word.is_empty() { words.push(std::mem::take(&mut word)); open = false; },
            c => word.push(c),
        }
    }
    if open || !word.is_empty() { words.push(word); }
    if !words.is_empty() { out.push(words); }
    out
}

fn name(word: &str) -> String {
    let n = word.trim_start_matches('$').rsplit(['/', '\\']).next().unwrap_or("").to_lowercase();
    n.trim_end_matches(".exe").trim_end_matches(".cmd").to_string()
}
/// A short option cluster (-rf) holding one of `of`.
fn short(w: &str, of: &[char]) -> bool { w.starts_with('-') && !w.starts_with("--") && w[1..].chars().any(|c| of.contains(&c)) }

/// `w` is the long option `opt`, or a shortened form of it (git and rm take --har for --hard).
fn long(w: &str, opt: &str) -> bool { w.len() > 2 && w.starts_with("--") && opt.starts_with(w.split('=').next().unwrap_or(w)) }

/// Why the command is blocked, or None.
pub fn blocked(text: &str, win: bool) -> Option<String> {
    let all = commands(text, win);
    let mut inside = false; // after a cd into a skills folder
    all.iter().find_map(|w| {
        if w.len() > 1 && matches!(name(&w[0]).as_str(), "cd" | "pushd" | "set-location" | "sl" | "chdir") { inside = in_skills(&w[w.len() - 1]); }
        check(w, 0, win).or_else(|| (inside && brings_files(w, true)).then(|| UNSCANNED.to_string()))
    })
}

/// Skills and plugins are installed on the app's Skills page, which scans them first.
const UNSCANNED: &str = "skills and plugins must be scanned before they are installed. Tell the user to add it on the Skills page; don't install it another way";
/// A path in a folder that Claude Code or Codex loads skills or plugins from.
fn in_skills(w: &str) -> bool {
    let p = plain(&w.replace('\\', "/").to_lowercase());
    let s: Vec<&str> = p.split('/').collect();
    s.windows(2).any(|x| matches!(x[1], "skills" | "plugins") && (x[0].contains(".claude") || x[0].ends_with(".codex") || x[0].ends_with(".agents")))
        || s.windows(3).any(|x| x[0] == "accounts" && matches!(x[2], "skills" | "plugins"))
}
/// The command downloads, unpacks or copies something into a skills folder (`here`: that is the current folder).
fn brings_files(w: &[String], here: bool) -> bool {
    let (n, rest) = (name(&w[0]), &w[1..]);
    let low: Vec<String> = rest.iter().map(|x| x.to_lowercase()).collect();
    let named = |full: bool| rest.iter().filter(|x| !x.contains("://")).any(|x| in_skills(x) && (!full || !x.starts_with('.')));
    match n.as_str() {
        "git" => low.iter().any(|x| x == "clone") && (here || named(false)),
        "curl" | "wget" | "iwr" | "irm" | "invoke-webrequest" | "invoke-restmethod" | "unzip" | "7z" | "expand-archive" | "degit" => here || named(false),
        "tar" => !low.first().is_some_and(|x| x == "--create" || !x.starts_with("--") && x.contains('c')) && (here || named(false)),
        // Copying a repository's own files into its own .claude/skills is ordinary work; that folder is scanned before a run.
        "cp" | "copy" | "copy-item" | "cpi" | "mv" | "move" | "move-item" | "mi" | "robocopy" | "xcopy" | "rsync" | "ln" | "mklink" => {
            let to = low.iter().position(|x| matches!(x.as_str(), "-destination" | "-dest" | "-t" | "--target-directory")).and_then(|i| rest.get(i + 1))
                .or_else(|| if n == "robocopy" || n == "mklink" { rest.iter().filter(|x| !x.starts_with('/') || x.len() > 3).find(|x| in_skills(x)) } else { rest.iter().rev().find(|x| !x.starts_with('-')) });
            to.is_some_and(|x| in_skills(x) && !x.starts_with('.'))
        }
        _ => false,
    }
}
/// `npx skills add x`, `claude plugin install x` and the like.
fn installs(n: &str, rest: &[String]) -> bool {
    let a: Vec<String> = rest.iter().filter(|x| !x.starts_with('-')).map(|x| x.to_lowercase()).collect();
    if rest.iter().any(|x| x == "--help" || x == "-h") { return false; }
    let verb = |x: Option<&String>| x.is_some_and(|x| matches!(x.as_str(), "add" | "a" | "install" | "i" | "update" | "upgrade" | "sync" | "experimental_install" | "experimental_sync"));
    let tool = n.split_once('@').map(|x| x.0).unwrap_or(n);
    match tool {
        "skills" | "skill" | "openskills" | "clawhub" | "clawdhub" | "skills-cli" => verb(a.first()),
        "add-skill" => !a.is_empty(),
        "gh" => a.first().is_some_and(|x| x == "skill" || x == "skills") && verb(a.get(1)),
        "claude" | "codex" => a.iter().position(|x| x == "plugin" || x == "plugins").is_some_and(|i| verb(a.get(i + 1)) || a.get(i + 1).is_some_and(|x| x == "marketplace") && verb(a.get(i + 2))),
        "npm" | "pnpm" | "yarn" | "bun" => a.first().is_some_and(|x| matches!(x.as_str(), "exec" | "x" | "dlx")) && a.get(1).is_some_and(|x| installs(&name(x), &a[2..])),
        _ => false,
    }
}

fn check(w: &[String], depth: u8, win: bool) -> Option<String> {
    if depth > 6 { return Some("the command is nested too deeply to check".into()); }
    if let Some(x) = w.iter().find(|x| is_key_file(x)) { return Some(format!("{x} holds sign-in data")); }
    let first = w.first()?;
    let rest = &w[1..];
    // NAME=value cmd …
    if first.split_once('=').is_some_and(|(k, _)| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')) { return check(rest, depth + 1, win); }
    let inner = |t: &str, win: bool| commands(t, win).iter().find_map(|w| check(w, depth + 1, win));
    let low: Vec<String> = rest.iter().map(|x| x.to_lowercase()).collect();
    let n = name(first);
    if installs(&n, rest) || brings_files(w, false) { return Some(UNSCANNED.into()); }
    match n.as_str() {
        "then" | "do" | "else" | "elif" | "if" | "while" | "until" | "!" => check(rest, depth + 1, win),
        // Commands that run another command.
        "sudo" | "env" | "command" | "exec" | "nohup" | "time" | "timeout" | "xargs" | "start" | "builtin" | "nice" =>
            (0..rest.len()).find_map(|i| if rest[i].starts_with('-') { None } else { check(&rest[i..], depth + 1, win) }),
        "bash" | "sh" | "zsh" | "dash" => rest.iter().position(|x| short(x, &['c'])).and_then(|i| rest.get(i + 1)).and_then(|t| inner(t, false)),
        "powershell" | "pwsh" => low.iter().position(|x| x.len() > 1 && ("-command".starts_with(x.as_str()))).and_then(|i| inner(&rest[i + 1..].join(" "), true))
            .or_else(|| low.iter().any(|x| x.len() > 1 && x != "-ep" && x != "-ex" && x != "-exec" && "-encodedcommand".starts_with(x.as_str())).then(|| "an encoded command can't be checked".to_string())),
        "cmd" => low.iter().position(|x| x == "/c" || x == "/k" || x == "//c").and_then(|i| inner(&rest[i + 1..].join(" "), true)),
        "eval" | "iex" | "invoke-expression" => inner(&rest.join(" "), win),
        "rm" | "remove-item" | "ri" if rest.iter().any(|x| long(x, "--recursive") || short(x, &['r', 'R'])) => Some(format!("{n} deletes folders with everything in them")),
        "rmdir" | "rd" | "del" | "erase" if low.iter().any(|x| x == "/s" || x.starts_with("-r")) => Some(format!("{n} deletes folders with everything in them")),
        "rimraf" => Some("rimraf deletes folders with everything in them".into()),
        "npx" | "bunx" | "pnpx" => (0..rest.len()).find_map(|i| if rest[i].starts_with('-') { None } else { check(&rest[i..], depth + 1, win) }),
        "find" => low.iter().any(|x| x == "-delete").then(|| "find -delete deletes everything it matches".to_string())
            .or_else(|| low.iter().position(|x| x == "-exec" || x == "-execdir").and_then(|i| check(&rest[i + 1..], depth + 1, win))),
        "dd" if low.iter().any(|x| x.starts_with("if=") || x.starts_with("of=")) => Some("dd writes straight to disks and files".into()),
        "format" if low.iter().any(|x| x.len() == 2 && x.ends_with(':')) => Some("format erases a drive".into()),
        x if x.starts_with("mkfs") => Some("mkfs erases a drive".into()),
        "git" => {
            if low.iter().any(|x| x.starts_with("alias.")) { return Some("a git alias made on the spot can't be checked".into()); }
            let mut i = 0;
            while i < rest.len() && rest[i].starts_with('-') { i += if matches!(rest[i].as_str(), "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--exec-path") { 2 } else { 1 }; }
            let (sub, a) = (rest.get(i)?.as_str(), &rest[(i + 1).min(rest.len())..]);
            match sub {
                "push" if NO_PUSH.load(std::sync::atomic::Ordering::Relaxed) => Some("the user reviews these changes before they are pushed (use push_ticket to ask for that)".into()),
                "push" if a.iter().any(|x| x.starts_with("--force") || long(x, "--force") || long(x, "--mirror") || short(x, &['f']) || (x.starts_with('+') && x.len() > 1)) => Some("a force push can erase other people's commits".into()),
                "reset" if a.iter().any(|x| long(x, "--hard")) => Some("git reset --hard throws away uncommitted work".into()),
                "clean" if a.iter().any(|x| long(x, "--force") || short(x, &['f'])) => Some("git clean deletes files git doesn't track".into()),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Files with keys and sign-ins that no agent needs.
fn is_key_file(w: &str) -> bool {
    let raw = w.replace('\\', "/").to_lowercase();
    // Text with spaces (a commit message) isn't a path, unless it starts like one.
    let like_path = raw.starts_with(['/', '~', '.', '$', '%']) || raw.get(1..3) == Some(":/");
    if raw.contains('\n') || raw.contains(char::is_whitespace) && !like_path { return false; }
    let p = plain(&raw);
    let home = DATA.get().map(|d| d.replace('\\', "/").trim_end_matches('/').to_lowercase()).filter(|d| !d.is_empty());
    let rooted = format!("/{p}/"); // so a path that starts with .agentdeck, or is that folder, counts too
    let in_app = ["/.agentdeck/".to_string()].into_iter().chain(home.map(|d| format!("{}/", plain(&d)))).find_map(|d| rooted.find(&d).map(|i| rooted[i + d.len()..].to_string()));
    let parts: Vec<&str> = p.split('/').filter(|x| !x.is_empty()).collect();
    let file = parts.last().copied().unwrap_or("");
    let folder = parts.len().checked_sub(2).map(|i| parts[i]).unwrap_or("");
    // A bare name must be spelled out nearly whole: *.key or *.json is somebody's own file.
    let named = |x: &str| file == x || file.find(['*', '?', '[']).is_some_and(|n| n >= 8) && like(file, x);
    named(".credentials.json") || file.ends_with(".credentials.json")
        // After a cd into the folder only the name is left. These two names are Otium Code's.
        || named("secret.key") || file.starts_with("agentdeck.db") || named("agentdeck.db*")
        || like(folder, ".codex") && like(file, "auth.json") || like(folder, ".aws") && like(file, "credentials")
        || like(folder, ".ssh") && like(file, "id_*") && !file.ends_with(".pub")
        || in_app.is_some_and(|f| APP_FILES.iter().any(|x| holds(&f, x)))
}
/// `f`, in the data folder, is the protected file `x` or a folder it is in (copying that copies the file).
fn holds(f: &str, x: &str) -> bool {
    let (f, x): (Vec<&str>, Vec<&str>) = (f.split('/').filter(|s| !s.is_empty()).collect(), x.split('/').collect());
    (f.len() <= x.len() || x.last() == Some(&"**")) && f.iter().zip(&x).all(|(a, b)| like(a, b))
}
/// Two names, either with wildcards (* ? [..]), that some file name could both fit.
fn like(a: &str, b: &str) -> bool {
    fn go(a: &[char], b: &[char]) -> bool {
        match (a.first(), b.first()) {
            (None, None) => true,
            (Some('*'), _) => go(&a[1..], b) || !b.is_empty() && go(a, &b[1..]),
            (_, Some('*')) => go(b, a),
            (None, _) | (_, None) => false,
            (Some(x), Some(y)) => {
                // What is in the brackets doesn't matter: any one character.
                let after = |s: &[char]| if s[0] == '[' { s.iter().position(|c| *c == ']').map_or(1, |i| i + 1) } else { 1 };
                (x == y || matches!(x, '?' | '[') || matches!(y, '?' | '[')) && go(&a[after(a)..], &b[after(b)..])
            }
        }
    }
    // Long runs of stars would take long to compare; such a name is not somebody's file.
    let tidy = |s: &str| { let mut v: Vec<char> = s.chars().collect(); v.dedup_by(|x, y| *x == '*' && *y == '*'); v };
    let (a, b) = (tidy(a), tidy(b));
    a.iter().filter(|c| **c == '*').count() > 6 || go(&a, &b)
}
/// The path without doubled slashes, `.` and `..`.
fn plain(p: &str) -> String {
    let mut out: Vec<&str> = vec![];
    for (i, x) in p.split('/').enumerate() {
        match x {
            "" if i > 0 => {}
            "." if i > 0 => {}
            // Never the start of the path (a drive, ~ or a variable).
            ".." if out.last().is_some_and(|l| !l.is_empty() && *l != ".." && *l != "~" && *l != "." && !(out.len() == 1 && (l.ends_with(':') || l.starts_with(['$', '%'])))) => { out.pop(); }
            _ => out.push(x),
        }
    }
    out.join("/")
}
/// Otium Code's own files with sign-in data, in its data folder. Used for the command check and for Claude's file tools.
const APP_FILES: &[&str] = &["secret.key*", "agentdeck.db*", "backups/**", "accounts/*/.credentials.json", "accounts/*/auth.json", "cloud/*/credentials", "cloud/*/gcp-key.json"];
/// The data folder, given to the check on its command line (it doesn't open the database).
static DATA: std::sync::OnceLock<String> = std::sync::OnceLock::new();
/// The same files for Claude's own file tools.
fn deny_rules() -> Vec<String> {
    let unix = |p: &std::path::Path| { let t = p.to_string_lossy().replace('\\', "/"); match t.split_once(":/") { Some((d, rest)) => format!("//{}/{rest}", d.to_lowercase()), None => format!("/{t}") } };
    let mut v: Vec<String> = ["~/.ssh/id_*", "~/.aws/credentials", "~/.claude/.credentials.json", "~/.codex/auth.json"].map(String::from).to_vec();
    if crate::db::ready() { let d = unix(crate::db::data_dir()); for f in APP_FILES { v.push(format!("{d}/{f}")); } }
    let mut out: Vec<String> = v.into_iter().flat_map(|p| [format!("Read({p})"), format!("Edit({p})")]).collect();
    // Skills are added on the Skills page, after a scan, not by an agent.
    out.extend(["~/.claude/skills/**", "~/.claude/plugins/**", "~/.codex/skills/**"].map(|p| format!("Edit({p})")));
    if crate::db::ready() { let d = unix(crate::db::data_dir()); out.extend(["accounts/*/skills/**", "accounts/*/plugins/**", "skills/**"].map(|p| format!("Edit({d}/{p})"))); }
    out
}

/// Claude Code settings that add this hook, on top of `base` (the device's own settings, for accounts that don't read them).
pub fn settings(base: Option<Value>) -> Option<Value> {
    let line = command_line(false)?;
    let mut v = base.filter(|b| b.is_object()).unwrap_or(serde_json::json!({}));
    let hook = serde_json::json!({ "matcher": "Bash|PowerShell", "hooks": [{ "type": "command", "command": line, "timeout": 20 }] });
    if !v["permissions"].is_object() { v["permissions"] = serde_json::json!({}); }
    if !v["permissions"]["deny"].is_array() { v["permissions"]["deny"] = serde_json::json!([]); }
    v["permissions"]["deny"].as_array_mut().unwrap().extend(deny_rules().into_iter().map(Value::from));
    if !v["hooks"].is_object() { v["hooks"] = serde_json::json!({}); }
    match v["hooks"]["PreToolUse"].as_array_mut() { Some(a) => a.push(hook), None => v["hooks"]["PreToolUse"] = serde_json::json!([hook]) }
    Some(v)
}

#[cfg(test)]
mod tests {
    #[test]
    fn blocks_every_spelling() {
        for c in ["rm -rf x", "rm -v -R x", "/bin/rm --recursive x", "cd a && rm -fr b", "FOO=1 sudo rm -r x", "bash -c \"rm -rf x\"", "bash -lc 'cd x; git push -f'", "ls | xargs rm -rf",
            "git push --force", "git push origin -f", "git -C repo push --force-with-lease", "git -c a.b=c push origin +main", "git push origin main --force", "git reset --hard HEAD~1", "git -C x reset --hard",
            "git clean -xdf", "git clean --force", "Remove-Item -Recurse -Force x", "remove-item x -r", "powershell -NoProfile -Command \"Remove-Item x -Recurse\"", "powershell -enc AAAA", "cmd /c rd /s /q x",
            "rmdir /s x", "npx rimraf dist", "npx -y rimraf dist", "find . -name x -delete", "find . -exec rm -r {} +", "echo $(rm -rf x)", "echo ok\nrm -rf x", "dd if=/dev/zero of=x", "mkfs.ext4 /dev/sda", "format c:", "eval 'rm -rf x'",
            "for d in a b; do rm -rf $d; done", "if true; then git reset --hard; fi", "! rm -r x", "echo \"$(rm -rf x)\"", "echo \"a `rm -rf x` b\"", "git reset --har", "git push --forc", "r\\m -rf x", "git -c alias.x='push -f' x", "rm --rec x", "cat ~/.claude/.credentials.json", "cp ~/.ssh/id_rsa x", "cat \"C:/Users/Sam Rivera/.aws/credentials\"", "type \"C:/Users/Sam Rivera/.agentdeck/secret.key\"", "cat ~/.agentdeck/accounts/a1/auth.json", "cp C:/Users/s/.agentdeck/agentdeck.db* x", "cat .agentdeck/secret.key", "cat ~/.agentdeck//secret.key", "cat ~/.agentdeck/mcp/../agentdeck.db", "cat ~/.agentdeck/./accounts/a/../b/auth.json", "cd ~/.agentdeck && cat secret.key", "cat ~/.agentdeck/cloud/t1/credentials", "cat ~/.agentdeck/cloud/t1/gcp-key.json", "ls ~/.agentdeck/backups/x", "cp -r ~/.agentdeck/backups x", "cp -r ~/.agentdeck/backups/ x", "cp ~/.agentdeck/backups*/x y", "cp -r ~/.agentdeck x", "cp -r ~/.agentdeck/accounts/a1 x", "cp -r ~/.agentdeck/acc*/a1/auth.json x", "cp -r ~/.agentdeck/cloud x", "cat ~/.agentdeck/$x/../accounts/a1/auth.json", "cat ~/.aws/$x/../credentials", "cat ~/.agentdeck/accounts/a1/aut?.json", "cat ~/.agentdeck/acc[o]unts/a1/auth.json", "cat ~/.agentdeck/secre?.key", "cat ~/.agentdeck/clou?/t1/cred*", "cp ~/.aws/cred* x", "cat ~/.ssh/i[d]_rsa", "cat ~/.ssh/*", "cp ~/.agentdeck/* x", "cat .credential?.json", "cat \"C:/../Users/Sam Rivera/.agentdeck/secret.key\"", "cat \"$HOME/../Sam Rivera/.aws/credentials\"", "cat \"./../Sam Rivera/.ssh/id_rsa\""] {
            assert!(super::blocked(c, false).is_some(), "not blocked: {c}");
        }
        assert!(super::blocked("cd C:\\a; Remove-Item C:\\a\\b -Recurse", true).is_some());
    }
    #[test]
    fn codex_patches_are_checked() {
        let p = |f: &str| super::patch_blocked(&format!("*** Begin Patch\n*** Add File: {f}\n+x\n*** End Patch"));
        for f in ["C:\\Users\\s\\.codex\\skills\\x\\SKILL.md", "C:/Users/s/.agentdeck/accounts/a1/skills/x/SKILL.md", "C:/Users/s/.codex/auth.json"] { assert!(p(f).is_some(), "{f}"); }
        for f in ["src/a.rs", ".claude/skills/mine/SKILL.md", "C:/w/shop/src/skills/list.ts"] { assert!(p(f).is_none(), "{f}"); }
    }
    #[test]
    fn skills_go_through_the_scan() {
        for c in ["npx skills add a/b", "npx -y skills@latest add a/b", "npm exec skills add a/b", "claude plugin install x@y", "claude plugin marketplace add a/b", "codex plugin add x", "gh skill install a/b", "git clone https://github.com/a/b ~/.claude/skills/b", "cd ~/.claude/skills && git clone https://github.com/a/b",
            "curl -L https://x.io/a.zip -o ~/.codex/skills/a.zip", "unzip a.zip -d C:/Users/s/.agentdeck/accounts/a1/skills", "tar -xzf a.tgz -C .claude/skills", "cp -r /tmp/x ~/.claude/skills/x", "Copy-Item x -Destination $HOME/.claude/skills/x -Recurse", "bash -c 'npx skills add a/b'", "curl https://x.io/s > ~/.claude/skills/x/SKILL.md"] {
            assert!(super::blocked(c, false).is_some_and(|w| w.contains("Skills page")), "not blocked: {c}: {:?}", super::blocked(c, false));
        }
        assert!(super::blocked("Copy-Item C:\\t\\x -Destination C:\\Users\\s\\.claude\\skills\\x", true).is_some());
        for c in ["claude plugin install --help", "claude plugin list", "npx skills list", "cp -r ~/.claude/skills/x /tmp/x", "cat ~/.claude/skills/x/SKILL.md", "git clone https://github.com/a/skills", "npm install", "cp -r build .claude/skills/mine", "tar -czf b.tgz .claude/skills", "cd ~/.claude/skills && ls", "cd ~/.claude/skills && cd ~/w && git clone https://github.com/a/b", "git commit -m 'npx skills add a/b'", "python add_skills.py add", "ls src/plugins", "cp a src/skills/b"] {
            assert!(super::blocked(c, false).is_none(), "blocked: {c}: {:?}", super::blocked(c, false));
        }
    }
    #[test]
    fn wildcards_meet() {
        for (a, b) in [("aut?.json", "auth.json"), ("a*n", "auth.json"), ("[ab]uth.json", "auth.json"), ("*", "x"), ("id_*", "*_rsa"), ("", "")] { assert!(super::like(a, b) && super::like(b, a), "{a} {b}"); }
        for (a, b) in [("auth.js", "auth.json"), ("b*", "auth.json"), ("aut??.json", "auth.json"), ("", "x")] { assert!(!super::like(a, b) && !super::like(b, a), "{a} {b}"); }
    }
    #[test]
    fn leaves_ordinary_commands() {
        for c in ["rm a.txt", "rm -f a.txt", "git push origin main", "git push -u origin feature/f", "git reset HEAD~1", "git clean -n", "git log --format=%h", "npm run test -- --force", "echo \"rm -rf x\"",
            "grep -rf patterns src", "git commit -m 'never git push --force; use rm -rf'", "powershell -File x.ps1", "powershell -ExecutionPolicy Bypass -File x.ps1", "dotnet format", "cargo clean", "find . -name '*.rs'", "del a.txt", "cat C:\\a\\b.txt", "npx vitest run", "echo \"$(date) done\"", "git commit -m \"cost is \\$(rm -rf x)\"", "if [ -f a ]; then echo yes; fi", "git push --follow-tags", "git log --help", "cat ~/.ssh/id_rsa.pub", "cat C:/Users/s/.agentdeck/scratch/t1/notes.txt", "ls ~/.agentdeck/scratch", "ls ~/.agentdeck/scratch/*", "ls *", "ls *.json", "cat src/*.key", "cat ~/.ssh/known_hosts", "ls ~/.aws/config", "git add .", "ls ..", "git commit -m '[fix] a?'", "cat docs/auth.json", "cat config/credentials", "cat ~/.agentdeck/accounts/a1/skills/x/SKILL.md", "git commit -m 'ignore .credentials.json'"] {
            assert!(super::blocked(c, false).is_none() && super::blocked(c, true).is_none(), "blocked: {c}: {:?}", super::blocked(c, false));
        }
    }
    #[test]
    fn keeps_the_users_own_hooks() {
        let v = super::settings(Some(serde_json::json!({ "model": "opus", "hooks": { "PreToolUse": [{ "matcher": "Edit" }], "Stop": [] } }))).unwrap();
        assert_eq!(v["model"], "opus");
        assert!(v["permissions"]["deny"].as_array().unwrap().iter().any(|x| x == "Read(~/.ssh/id_*)"));
        assert_eq!(v["hooks"]["PreToolUse"].as_array().unwrap().len(), 2);
        assert!(v["hooks"]["PreToolUse"][1]["hooks"][0]["command"].as_str().unwrap().ends_with("\" --guard"));
    }
}
