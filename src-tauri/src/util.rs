//! Small helpers shared by every module.
use serde_json::Value;

pub type R<T> = anyhow::Result<T>;

pub fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub fn uid(prefix: &str) -> String {
    format!("{prefix}{}", &uuid::Uuid::new_v4().simple().to_string()[..16])
}

/// String field (empty string when missing / null).
pub fn s(v: &Value, k: &str) -> String {
    match &v[k] { Value::String(x) => x.clone(), Value::Number(n) => n.to_string(), _ => String::new() }
}
/// Optional non-empty string field.
pub fn os(v: &Value, k: &str) -> Option<String> {
    match &v[k] { Value::String(x) if !x.is_empty() => Some(x.clone()), Value::Number(n) => Some(n.to_string()), _ => None }
}
pub fn i(v: &Value, k: &str) -> i64 {
    match &v[k] { Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)).unwrap_or(0), Value::Bool(b) => *b as i64, _ => 0 }
}
pub fn oi(v: &Value, k: &str) -> Option<i64> {
    match &v[k] { Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)), _ => None }
}
pub fn b(v: &Value, k: &str) -> bool {
    match &v[k] { Value::Bool(b) => *b, Value::Number(n) => n.as_f64().unwrap_or(0.0) != 0.0, Value::String(s) => s == "1" || s == "true", _ => false }
}
pub fn has(v: &Value, k: &str) -> bool {
    v.get(k).is_some()
}

/// Parse a JSON array of ids stored as text.
pub fn ids(text: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(text).unwrap_or_default()
}
pub fn ids_of(v: &Value, k: &str) -> Vec<String> {
    match &v[k] {
        Value::String(t) => ids(t),
        Value::Array(a) => a.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
        _ => vec![],
    }
}

pub fn slugify(s: &str, max: usize) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in s.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() { out.push(c); dash = false; } else if !dash && !out.is_empty() { out.push('-'); dash = true; }
    }
    let t: String = out.trim_matches('-').chars().take(max).collect();
    t.trim_end_matches('-').to_string()
}

pub fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.to_string() } else { s.chars().take(max).collect() }
}

/// truncate() for text people read: a cut shows as "…".
pub fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.to_string() } else { format!("{}…", truncate(s, max).trim_end()) }
}

pub fn tail(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max { s.to_string() } else { s.chars().skip(n - max).collect() }
}

/// Crude HTML → text for prompts.
pub fn html_to_text(html: &str) -> String {
    use once_cell::sync::Lazy;
    use regex::Regex;
    static RE: Lazy<Vec<(Regex, &'static str)>> = Lazy::new(|| {
        vec![
            (Regex::new(r"(?is)<(script|style)[^>]*>.*?</(script|style)>").unwrap(), ""),
            (Regex::new(r"(?i)<br\s*/?>").unwrap(), "\n"),
            (Regex::new(r"(?i)<li[^>]*>").unwrap(), "\n- "),
            (Regex::new(r"(?i)</(p|div|h\d|tr|li|pre|blockquote)>").unwrap(), "\n"),
            (Regex::new(r"<[^>]+>").unwrap(), ""),
            (Regex::new(r"\n{3,}").unwrap(), "\n\n"),
        ]
    });
    let mut t = html.to_string();
    for (re, rep) in RE.iter() { t = re.replace_all(&t, *rep).to_string(); }
    t.replace("&nbsp;", " ").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&")
        .trim().to_string()
}

/// A network error in words: which site couldn't be reached, without the full address of the request.
pub fn plain(text: &str) -> String {
    static URL: once_cell::sync::Lazy<regex::Regex> = once_cell::sync::Lazy::new(|| regex::Regex::new(r"error sending request for url \(https?://([^/:)]+)[^)]*\)").unwrap());
    static API: once_cell::sync::Lazy<regex::Regex> = once_cell::sync::Lazy::new(|| regex::Regex::new(r#"(bitbucket|github|gitlab) API \d{3}[^:{]*:\s*\{[^;]*?"message":\s*"([^"]+)"[^;]*"#).unwrap());
    let t = URL.replace_all(text, "Couldn't reach $1. Check your internet connection");
    API.replace_all(&t, |c: &regex::Captures| format!("{} says: {}", match &c[1] { "bitbucket" => "Bitbucket", "github" => "GitHub", _ => "GitLab" }, &c[2])).into_owned()
}

/// Whether a git host refused a pull request because the branch has nothing its base doesn't have.
pub fn nothing_to_merge(error: &str) -> bool { error.contains("There are no changes to be pulled") || error.contains("No commits between") }

/// A job's error without the repos that only had nothing to merge. None: every repo in it was like that.
pub fn real_failures(error: &str) -> Option<String> {
    let (head, list) = match error.strip_prefix("Some repos failed: ") { Some(l) => ("Some repos failed: ", l), None => ("", error) };
    let left: Vec<&str> = list.split("; ").filter(|x| !nothing_to_merge(x)).collect();
    (!left.is_empty()).then(|| format!("{head}{}", left.join("; ")))
}

#[cfg(test)]
mod tests {
    #[test]
    fn nothing_to_merge_is_no_failure() {
        let empty = r#"app: bitbucket API 400 Bad Request: {"type": "error", "error": {"message": "There are no changes to be pulled"}}"#;
        assert_eq!(super::real_failures(empty), None);
        assert_eq!(super::real_failures(&format!("Some repos failed: {empty}")), None);
        assert_eq!(super::real_failures(&format!("{empty}; web: push rejected")).as_deref(), Some("web: push rejected"));
        assert_eq!(super::real_failures("web: push rejected; again").as_deref(), Some("web: push rejected; again"));
    }
    #[test]
    fn errors_show_no_address() {
        assert_eq!(super::plain("Jira: error sending request for url (https://acme.atlassian.net/rest/api/3/search?jql=a%20b)"), "Jira: Couldn't reach acme.atlassian.net. Check your internet connection");
        assert_eq!(super::plain("Not found"), "Not found");
        assert_eq!(super::plain(r#"api: bitbucket API 400 Bad Request: {"type": "error", "error": {"message": "There are no changes to be pulled"}}; web: x"#), "api: Bitbucket says: There are no changes to be pulled; web: x");
    }
}
