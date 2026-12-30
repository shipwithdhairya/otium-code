//! Jira + Confluence Cloud client (site URL + email + API token per account).
use crate::bus;
use crate::db;
use crate::secrets::{dec, encrypt};
use crate::util::*;
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use once_cell::sync::Lazy;
use serde_json::{json, Value};

pub static HTTP: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder().user_agent("agentdeck").timeout(std::time::Duration::from_secs(60)).build().unwrap()
});

pub fn list() -> Vec<Value> { db::all("SELECT * FROM atlassian_accounts ORDER BY created_at", &[]) }
pub fn get(id: &str) -> Option<Value> { db::get("SELECT * FROM atlassian_accounts WHERE id = ?1", &[&id]) }
pub fn public(a: &Value) -> Value { let mut v = a.clone(); v.as_object_mut().unwrap().remove("secret"); v }
pub fn must(id: &str) -> R<Value> { get(id).ok_or_else(|| anyhow::anyhow!("Atlassian account not found")) }

fn norm_site(u: &str) -> String {
    let mut u = u.trim().trim_end_matches('/').to_string();
    // Always encrypted: the sign-in goes with every request (plain http only for a server on this machine).
    let local = ["http://127.0.0.1", "http://localhost"].iter().any(|l| u.strip_prefix(l).is_some_and(|r| r.is_empty() || r.starts_with([':', '/'])));
    if !local { if let Some(r) = u.strip_prefix("http://") { u = format!("https://{r}"); } }
    if !u.contains("://") { u = format!("https://{u}"); }
    for cut in ["/wiki", "/jira"] { if let Some(p) = u.find(cut) { u.truncate(p); } }
    u
}

fn changed() { bus::invalidate("accounts"); bus::invalidate("graph"); }

pub async fn create(i: &Value) -> R<Value> {
    let id = uid("at_");
    db::run("INSERT INTO atlassian_accounts(id, label, site_url, email, secret, created_at) VALUES(?1,?2,?3,?4,?5,?6)",
        &[&id, &s(i, "label"), &norm_site(&s(i, "site_url")), &s(i, "email").trim(), &encrypt(s(i, "token").trim()), &now()]);
    let _ = refresh_identity(&id).await;
    changed();
    Ok(public(&get(&id).unwrap()))
}

pub async fn update(id: &str, p: &Value) -> R<()> {
    let a = must(id)?;
    let site = os(p, "site_url").map(|x| norm_site(&x)).unwrap_or(s(&a, "site_url"));
    let secret = os(p, "token").map(|t| encrypt(t.trim())).unwrap_or(s(&a, "secret"));
    let poll = if has(p, "poll_enabled") { b(p, "poll_enabled") as i64 } else { i(&a, "poll_enabled") };
    db::run("UPDATE atlassian_accounts SET label=?1, site_url=?2, email=?3, secret=?4, poll_enabled=?5 WHERE id=?6",
        &[&os(p, "label").unwrap_or(s(&a, "label")), &site, &os(p, "email").unwrap_or(s(&a, "email")), &secret, &poll, &id]);
    if has(p, "token") || has(p, "email") || has(p, "site_url") { let _ = refresh_identity(id).await; }
    changed();
    Ok(())
}

pub fn delete(id: &str) { db::run("DELETE FROM atlassian_accounts WHERE id = ?1", &[&id]); changed(); }

pub async fn req(a: &Value, method: &str, path: &str, body: Option<Value>) -> R<Value> {
    let auth = format!("Basic {}", B64.encode(format!("{}:{}", s(a, "email"), dec(a, "secret"))));
    let url = format!("{}{}", s(a, "site_url"), path);
    let mut r = HTTP.request(method.parse()?, &url).header("Authorization", auth).header("Accept", "application/json");
    if let Some(b) = body { r = r.json(&b); }
    let res = r.send().await?;
    let status = res.status();
    let text = res.text().await.unwrap_or_default();
    if !status.is_success() { anyhow::bail!("Atlassian {} on {}: {}", status, path, truncate(&text, 400)); }
    Ok(if text.is_empty() { Value::Null } else { serde_json::from_str(&text).unwrap_or(Value::Null) })
}

/// Downloads a Jira attachment's bytes (Jira sends a redirect to its media store, which reqwest follows).
pub async fn attachment_bytes(a: &Value, id: &str, thumbnail: bool) -> R<(String, Vec<u8>)> {
    if !id.chars().all(|c| c.is_ascii_digit()) { anyhow::bail!("Bad attachment id"); }
    let auth = format!("Basic {}", B64.encode(format!("{}:{}", s(a, "email"), dec(a, "secret"))));
    let url = format!("{}/rest/api/3/attachment/{}/{id}", s(a, "site_url"), if thumbnail { "thumbnail" } else { "content" });
    let res = HTTP.get(&url).header("Authorization", auth).send().await?;
    let status = res.status();
    if !status.is_success() { anyhow::bail!("Jira returned {status} for attachment {id}"); }
    let mime = res.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("application/octet-stream").to_string();
    Ok((mime, res.bytes().await?.to_vec()))
}

/// An attachment as a data: URL, for previews (images up to 15 MB).
pub async fn attachment_preview(a: &Value, id: &str, thumbnail: bool) -> R<Value> {
    let (mime, bytes) = attachment_bytes(a, id, thumbnail).await?;
    if bytes.len() > 15 * 1024 * 1024 { anyhow::bail!("Too large to preview"); }
    Ok(json!({ "url": format!("data:{mime};base64,{}", B64.encode(&bytes)) }))
}

/// Saves an attachment under the data folder and opens it with its usual app. Programs and scripts are never
/// opened: the folder is shown instead, so nothing from a ticket runs by accident.
pub async fn open_attachment(a: &Value, id: &str, filename: &str) -> R<Value> {
    let (_, bytes) = attachment_bytes(a, id, false).await?;
    save_and_open(&format!("jira-{id}"), filename, bytes)
}

fn save_and_open(folder: &str, filename: &str, bytes: Vec<u8>) -> R<Value> {
    let id = folder;
    let safe: String = filename.chars().map(|c| if r#"<>:"/\|?*"#.contains(c) || c.is_control() { '_' } else { c }).collect();
    let dir = crate::db::data_dir().join("attachments").join(id);
    std::fs::create_dir_all(&dir)?;
    let safe = safe.trim().trim_end_matches(['.', ' ']).to_string(); // Windows drops these: "a.exe." would become a.exe
    let path = dir.join(if safe.is_empty() { "attachment".to_string() } else { safe });
    std::fs::write(&path, bytes)?;
    // Mark it as downloaded, so Windows and Office treat it with care.
    #[cfg(windows)]
    let _ = std::fs::write(format!("{}:Zone.Identifier", path.display()), "[ZoneTransfer]\r\nZoneId=3\r\n");
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    // Plain documents, pictures and media open; anything else (programs, scripts, web pages, files with macros) is shown in its folder.
    const SAFE: &[&str] = &["pdf", "txt", "md", "log", "csv", "tsv", "json", "xml", "yaml", "yml", "png", "jpg", "jpeg", "gif", "webp", "bmp", "heic", "tif", "tiff",
        "docx", "xlsx", "pptx", "odt", "ods", "odp", "mp4", "mov", "webm", "avi", "mkv", "mp3", "wav", "m4a", "ogg"];
    if !SAFE.contains(&ext.as_str()) {
        tauri_plugin_opener::reveal_item_in_dir(&path)?;
        return Ok(json!({ "path": path, "revealed": true }));
    }
    tauri_plugin_opener::open_path(&path, None::<&str>)?;
    Ok(json!({ "path": path, "revealed": false }))
}

/// Absolute URL on this account's own site for `href` (absolute or site-relative), or an error for any other host.
fn on_site(a: &Value, href: &str) -> R<String> {
    let site = s(a, "site_url").trim_end_matches('/').to_string();
    let url = if href.starts_with('/') { format!("{site}{href}") } else { href.to_string() };
    let at = |u: &str| reqwest::Url::parse(u).ok().filter(|x| x.host_str().is_some()).map(|x| x.origin());
    if at(&url).is_none() || at(&url) != at(&site) { anyhow::bail!("Only links on {site} can be loaded"); }
    Ok(url)
}

/// Bytes of a file on the Atlassian site (Confluence attachments, pictures in pages), fetched with your sign-in.
/// Redirects to Atlassian's media store are followed; reqwest drops the sign-in header when the host changes.
async fn site_bytes(a: &Value, href: &str) -> R<(String, Vec<u8>)> {
    let url = on_site(a, href)?;
    let auth = format!("Basic {}", B64.encode(format!("{}:{}", s(a, "email"), dec(a, "secret"))));
    let res = HTTP.get(&url).header("Authorization", auth).send().await?;
    let status = res.status();
    if !status.is_success() { anyhow::bail!("The site returned {status}"); }
    let mime = res.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("application/octet-stream").to_string();
    Ok((mime, res.bytes().await?.to_vec()))
}

pub async fn asset_preview(a: &Value, href: &str) -> R<Value> {
    let (mime, bytes) = site_bytes(a, href).await?;
    if bytes.len() > 15 * 1024 * 1024 { anyhow::bail!("Too large to preview"); }
    Ok(json!({ "url": format!("data:{mime};base64,{}", B64.encode(&bytes)) }))
}

pub async fn open_asset(a: &Value, href: &str, filename: &str, key: &str) -> R<Value> {
    let (_, bytes) = site_bytes(a, href).await?;
    let key: String = key.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(60).collect();
    save_and_open(&format!("conf-{key}"), filename, bytes)
}

/// Where a Confluence short link (/wiki/x/…) leads: follows its redirects (with your sign-in) and returns the final URL.
pub async fn resolve_link(a: &Value, href: &str) -> R<Value> {
    let url = on_site(a, href)?;
    let auth = format!("Basic {}", B64.encode(format!("{}:{}", s(a, "email"), dec(a, "secret"))));
    let res = HTTP.get(&url).header("Authorization", auth).header("Accept", "text/html").send().await?;
    Ok(json!({ "url": res.url().as_str() }))
}

pub async fn refresh_identity(id: &str) -> R<Value> {
    let a = must(id)?;
    let me = req(&a, "GET", "/rest/api/3/myself", None).await?;
    db::run("UPDATE atlassian_accounts SET account_id = ?1, display_name = ?2 WHERE id = ?3", &[&s(&me, "accountId"), &s(&me, "displayName"), &id]);
    Ok(me)
}

// ---------- Jira ----------
pub async fn search_issues(a: &Value, jql: &str, max: i64, next: Option<String>) -> R<Value> {
    let mut body = json!({ "jql": jql, "maxResults": max, "fields": ["summary","status","assignee","priority","updated","issuetype","project","reporter"] });
    if let Some(n) = next { body["nextPageToken"] = json!(n); }
    let r = req(a, "POST", "/rest/api/3/search/jql", Some(body)).await?;
    let site = s(a, "site_url");
    let issues: Vec<Value> = r["issues"].as_array().cloned().unwrap_or_default().into_iter().map(|x| {
        let f = &x["fields"];
        json!({
            "key": x["key"], "id": x["id"], "summary": f["summary"], "status": f["status"]["name"],
            "statusCategory": f["status"]["statusCategory"]["key"], "priority": f["priority"]["name"],
            "type": f["issuetype"]["name"], "typeIcon": f["issuetype"]["iconUrl"], "project": f["project"]["key"],
            "assignee": f["assignee"]["displayName"], "reporter": f["reporter"]["displayName"], "updated": f["updated"],
            "url": format!("{site}/browse/{}", s(&x, "key")),
        })
    }).collect();
    Ok(json!({ "issues": issues, "nextPageToken": r["nextPageToken"] }))
}

pub async fn get_issue(a: &Value, key: &str) -> R<Value> {
    let r = req(a, "GET", &format!("/rest/api/3/issue/{}?expand=renderedFields&fields=summary,status,assignee,reporter,priority,issuetype,project,description,comment,updated,created,duedate,labels,parent,components,fixVersions,attachment,subtasks,issuelinks", urlencoding::encode(key)), None).await?;
    let f = &r["fields"];
    let rendered = r["renderedFields"]["comment"]["comments"].as_array().cloned().unwrap_or_default();
    let comments: Vec<Value> = f["comment"]["comments"].as_array().cloned().unwrap_or_default().iter().enumerate().map(|(n, c)| json!({
        "id": c["id"], "author": c["author"]["displayName"], "authorId": c["author"]["accountId"], "created": c["created"],
        "html": rendered.get(n).map(|x| x["body"].clone()).unwrap_or(json!("")),
    })).collect();
    Ok(json!({
        "key": r["key"], "summary": f["summary"], "status": f["status"]["name"], "priority": f["priority"]["name"],
        "type": f["issuetype"]["name"], "project": f["project"]["key"], "assignee": f["assignee"]["displayName"], "assigneeId": f["assignee"]["accountId"],
        "reporter": f["reporter"]["displayName"], "reporterId": f["reporter"]["accountId"], "labels": f["labels"], "parent": f["parent"]["key"],
        "descriptionHtml": r["renderedFields"]["description"].as_str().unwrap_or(""), "comments": comments,
        "created": f["created"], "updated": f["updated"], "due": f["duedate"], "parentSummary": f["parent"]["fields"]["summary"],
        "components": f["components"].as_array().map(|x| x.iter().map(|c| c["name"].clone()).collect::<Vec<_>>()),
        "fixVersions": f["fixVersions"].as_array().map(|x| x.iter().map(|c| c["name"].clone()).collect::<Vec<_>>()),
        "subtasks": f["subtasks"].as_array().map(|x| x.iter().map(|t| json!({ "key": t["key"], "summary": t["fields"]["summary"], "status": t["fields"]["status"]["name"] })).collect::<Vec<_>>()),
        "links": f["issuelinks"].as_array().map(|x| x.iter().map(|l| {
            let (dir, other) = if l["outwardIssue"].is_object() { (&l["type"]["outward"], &l["outwardIssue"]) } else { (&l["type"]["inward"], &l["inwardIssue"]) };
            json!({ "relation": dir, "key": other["key"], "summary": other["fields"]["summary"], "status": other["fields"]["status"]["name"] })
        }).collect::<Vec<_>>()),
        "attachments": f["attachment"].as_array().map(|x| x.iter().map(|t| json!({
            "id": t["id"], "filename": t["filename"], "mimeType": t["mimeType"], "size": t["size"], "created": t["created"], "author": t["author"]["displayName"],
        })).collect::<Vec<_>>()).unwrap_or_default(),
        "url": format!("{}/browse/{}", s(a, "site_url"), s(&r, "key")),
    }))
}

/// The tickets this one is linked to, and whether they are done: [{relation, key, summary, done}].
pub async fn links(a: &Value, key: &str) -> R<Vec<Value>> {
    let r = req(a, "GET", &format!("/rest/api/3/issue/{}?fields=issuelinks", urlencoding::encode(key)), None).await?;
    Ok(r["fields"]["issuelinks"].as_array().cloned().unwrap_or_default().iter().map(|l| {
        let (dir, other) = if l["outwardIssue"].is_object() { (&l["type"]["outward"], &l["outwardIssue"]) } else { (&l["type"]["inward"], &l["inwardIssue"]) };
        json!({ "relation": dir, "key": other["key"], "summary": other["fields"]["summary"], "done": other["fields"]["status"]["statusCategory"]["key"] == "done" })
    }).collect())
}

pub async fn list_issue_comments(a: &Value, key: &str) -> R<Vec<Value>> {
    let r = req(a, "GET", &format!("/rest/api/3/issue/{}/comment?orderBy=created&maxResults=100&expand=renderedBody", urlencoding::encode(key)), None).await?;
    Ok(r["comments"].as_array().cloned().unwrap_or_default().into_iter().map(|c| json!({
        "id": s(&c, "id"), "author": c["author"]["displayName"], "authorId": c["author"]["accountId"], "created": c["created"], "html": c["renderedBody"].as_str().unwrap_or(""),
    })).collect())
}

pub async fn add_issue_comment(a: &Value, key: &str, text: &str, link: Option<&str>) -> R<Value> {
    let build = |mut doc: Value| {
        if let Some(href) = link {
            let l = json!({ "type": "text", "text": href, "marks": [{ "type": "link", "attrs": { "href": href } }] });
            let blocks = doc["content"].as_array_mut().unwrap();
            match blocks.last_mut().filter(|x| x["type"] == "paragraph").and_then(|x| x["content"].as_array_mut()) {
                Some(c) => { c.push(json!({ "type": "text", "text": " " })); c.push(l); }
                None => blocks.push(json!({ "type": "paragraph", "content": [l] })),
            }
        }
        json!({ "body": doc })
    };
    let path = format!("/rest/api/3/issue/{}/comment", urlencoding::encode(key));
    match req(a, "POST", &path, Some(build(crate::md::adf(text)))).await {
        // Jira refused the formatted version: post it as plain text rather than lose it.
        Err(e) if e.to_string().starts_with("Atlassian 400") => req(a, "POST", &path, Some(build(crate::md::plain_adf(text)))).await.map_err(|_| e),
        r => r,
    }
}

// ---------- Confluence ----------
pub async fn list_spaces(a: &Value) -> R<Value> {
    let r = req(a, "GET", "/wiki/api/v2/spaces?limit=100&sort=name", None).await?;
    Ok(Value::Array(r["results"].as_array().cloned().unwrap_or_default().into_iter().map(|x| json!({ "id": x["id"], "key": x["key"], "name": x["name"], "type": x["type"] })).collect()))
}

/// Page of Confluence search results: { results, total }.
pub async fn search_confluence(a: &Value, cql: &str, start: i64, limit: i64) -> R<Value> {
    // Confluence ignores `start` in this search: what comes after the first 100 is only reached through its "next" links.
    let (start, limit) = (start.max(0) as usize, limit.clamp(1, 1000) as usize);
    let want = start.saturating_add(limit).min(5000);
    let mut path = format!("/wiki/rest/api/search?limit={}&cql={}", want.min(100), urlencoding::encode(cql));
    let site = s(a, "site_url");
    let (mut hits, mut total) = (vec![], None);
    for _ in 0..50 {
        let r = req(a, "GET", &path, None).await?;
        total = total.or(r["totalSize"].as_i64());
        let page = r["results"].as_array().cloned().unwrap_or_default();
        let empty = page.is_empty();
        hits.extend(page);
        // A path on the same site, given with or without "/wiki".
        match os(&r["_links"], "next").filter(|n| n.starts_with('/') && !empty && hits.len() < want) {
            Some(n) => path = if n.starts_with("/wiki/") { n } else { format!("/wiki{n}") },
            None => break,
        }
    }
    let results = Value::Array(hits.into_iter().skip(start).take(limit).filter(|x| x["content"]["id"].is_string()).map(|x| json!({
        "id": x["content"]["id"], "title": x["content"]["title"], "type": x["content"]["type"], "space": x["resultGlobalContainer"]["title"],
        "excerpt": s(&x, "excerpt").replace("@@@hl@@@", "").replace("@@@endhl@@@", ""), "lastModified": x["lastModified"],
        "url": format!("{site}/wiki{}", s(&x, "url")),
    })).collect());
    Ok(json!({ "results": results, "total": total }))
}

/// Roughly how many issues a JQL matches (Jira's fast count). Null if the site doesn't offer it.
pub async fn count_issues(a: &Value, jql: &str) -> R<Value> {
    // Jira's count ignores ORDER BY but rejects nothing; strip it anyway to keep the query cheap.
    let q = jql.split(" ORDER BY ").next().unwrap_or(jql).to_string();
    Ok(match req(a, "POST", "/rest/api/3/search/approximate-count", Some(json!({ "jql": q }))).await {
        Ok(r) => json!({ "count": r["count"] }),
        Err(_) => json!({ "count": null }),
    })
}

/// A Confluence page or blog post, with its attachments and comments (footer comments, oldest first).
pub async fn get_page(a: &Value, id: &str) -> R<Value> {
    let id = urlencoding::encode(id).to_string();
    let (kind, r) = match req(a, "GET", &format!("/wiki/api/v2/pages/{id}?body-format=view"), None).await {
        Ok(r) => ("pages", r),
        Err(e) => match req(a, "GET", &format!("/wiki/api/v2/blogposts/{id}?body-format=view"), None).await { Ok(r) => ("blogposts", r), Err(_) => return Err(e) },
    };
    let site = s(a, "site_url");
    let attachments = req(a, "GET", &format!("/wiki/api/v2/{kind}/{id}/attachments?limit=100"), None).await.ok()
        .and_then(|x| x["results"].as_array().cloned()).unwrap_or_default().into_iter().map(|t| json!({
            "id": t["id"], "filename": t["title"], "mimeType": t["mediaType"], "size": t["fileSize"], "created": t["createdAt"],
            "download": format!("/wiki{}", s(&t, "downloadLink")),
        })).collect::<Vec<_>>();
    let mut comments = req(a, "GET", &format!("/wiki/api/v2/{kind}/{id}/footer-comments?body-format=view&limit=100"), None).await.ok()
        .and_then(|x| x["results"].as_array().cloned()).unwrap_or_default();
    // Names of comment authors (the v2 API gives ids only).
    let mut names = std::collections::HashMap::<String, String>::new();
    for c in &comments {
        let aid = s(&c["version"], "authorId");
        if aid.is_empty() || names.contains_key(&aid) { continue; }
        let n = req(a, "GET", &format!("/wiki/rest/api/user?accountId={}", urlencoding::encode(&aid)), None).await.ok().map(|u| s(&u, "displayName")).unwrap_or_default();
        names.insert(aid, n);
    }
    let comments: Vec<Value> = comments.drain(..).map(|c| json!({
        "id": c["id"], "author": names.get(&s(&c["version"], "authorId")).cloned().filter(|n| !n.is_empty()), "created": c["version"]["createdAt"],
        "html": c["body"]["view"]["value"].as_str().unwrap_or(""),
    })).collect();
    Ok(json!({ "id": r["id"], "title": r["title"], "spaceId": r["spaceId"], "version": r["version"]["number"], "kind": kind,
        "updated": r["version"]["createdAt"], "html": r["body"]["view"]["value"].as_str().unwrap_or(""),
        "url": format!("{site}/wiki{}", s(&r["_links"], "webui")), "attachments": attachments, "comments": comments }))
}

pub async fn my_confluence_tasks(a: &Value) -> R<Vec<Value>> {
    let mut acc_id = s(a, "account_id");
    if acc_id.is_empty() { acc_id = s(&refresh_identity(&s(a, "id")).await?, "accountId"); }
    let r = req(a, "GET", &format!("/wiki/api/v2/tasks?assigned-to={}&status=incomplete&body-format=storage&limit=100", urlencoding::encode(&acc_id)), None).await?;
    Ok(r["results"].as_array().cloned().unwrap_or_default().into_iter().map(|t| json!({
        "id": s(&t, "id"), "pageId": t["pageId"], "text": html_to_text(t["body"]["storage"]["value"].as_str().unwrap_or("")),
        "createdAt": t["createdAt"], "dueAt": t["dueAt"],
    })).collect())
}
