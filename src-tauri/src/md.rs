//! Markdown (what agents write) -> Jira's document format (ADF) and Confluence's storage HTML, so bold, code, lists,
//! tables and links show as formatting instead of literal `**` and backticks.
use pulldown_cmark::{html, CodeBlockKind, CowStr, Event, HeadingLevel, Options, Parser, Tag, TagEnd, TextMergeStream};
use serde_json::{json, Value};

fn parse(text: &str) -> impl Iterator<Item = Event<'_>> {
    // Text that merely looks like HTML stays visible, and every line break the author typed is kept.
    TextMergeStream::new(Parser::new_ext(text, Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH).map(|e| match e {
        Event::Html(t) | Event::InlineHtml(t) => if is_br(&t) { Event::HardBreak } else { Event::Text(t) },
        Event::SoftBreak => Event::HardBreak,
        e => e,
    }))
}
fn is_br(t: &str) -> bool { matches!(t.trim().to_ascii_lowercase().as_str(), "<br>" | "<br/>" | "<br />") }
fn web_link(u: &str) -> bool { ["http://", "https://", "mailto:"].iter().any(|p| u.starts_with(p)) }

/// Markdown -> Confluence storage HTML. Pictures become links (storage needs attachments for them).
pub fn storage(text: &str) -> String {
    let text = &portable(text);
    let mut out = String::new();
    html::push_html(&mut out, parse(text).map(|e| match e {
        Event::Start(Tag::Image { link_type, dest_url, title, id }) => Event::Start(Tag::Link { link_type, dest_url, title, id }),
        Event::End(TagEnd::Image) => Event::End(TagEnd::Link),
        Event::Start(Tag::CodeBlock(_)) => Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(CowStr::Borrowed("")))),
        e => e,
    }));
    out
}

/// Text -> ADF inline nodes; `[~accountid:ID]` (Jira's wiki tag) becomes a mention.
fn inline(text: &str, marks: &[Value]) -> Vec<Value> {
    static RE: once_cell::sync::Lazy<regex::Regex> = once_cell::sync::Lazy::new(|| regex::Regex::new(r"\[~(?:accountid:)?([A-Za-z0-9:_-]{6,})\]").unwrap());
    let node = |t: &str| { let mut n = json!({ "type": "text", "text": t }); if !marks.is_empty() { n["marks"] = json!(marks); } n };
    let (mut c, mut last) = (vec![], 0);
    for m in RE.captures_iter(text) {
        let whole = m.get(0).unwrap();
        if whole.start() > last { c.push(node(&text[last..whole.start()])); }
        c.push(json!({ "type": "mention", "attrs": { "id": &m[1] } }));
        last = whole.end();
    }
    if last < text.len() { c.push(node(&text[last..])); }
    c
}

/// Builds nested ADF nodes. `auto` marks a paragraph opened for text that markdown leaves bare (list items, table cells).
struct Build { stack: Vec<(Value, Vec<Value>, bool)>, marks: Vec<Value>, in_head: bool }
impl Build {
    fn kind(&self) -> &str { self.stack.last().and_then(|f| f.0["type"].as_str()).unwrap_or("") }
    fn open(&mut self, node: Value) { self.close_auto(); self.stack.push((node, vec![], false)); }
    fn close_auto(&mut self) { if self.stack.last().is_some_and(|f| f.2) { self.pop(); } }
    fn close(&mut self) { self.close_auto(); self.pop(); }
    fn pop(&mut self) {
        let (mut node, mut kids, _) = self.stack.pop().unwrap();
        let kind = node["type"].as_str().unwrap_or("").to_string();
        // A list item must start with a paragraph (or code), and a cell can't be empty.
        if (kind == "listItem" && !kids.first().is_some_and(|k| k["type"] == "paragraph" || k["type"] == "codeBlock")) || (kids.is_empty() && kind.starts_with("table")) {
            kids.insert(0, json!({ "type": "paragraph", "content": [] }));
        }
        let parent = &mut self.stack.last_mut().unwrap().1;
        if kind == "group" { parent.extend(kids); return; }
        node["content"] = json!(kids);
        parent.push(node);
    }
    fn push(&mut self, nodes: Vec<Value>) {
        if !matches!(self.kind(), "paragraph" | "heading" | "codeBlock") { self.stack.push((json!({ "type": "paragraph" }), vec![], true)); }
        self.stack.last_mut().unwrap().1.extend(nodes);
    }
}

/// Markdown -> Jira ADF document.
pub fn adf(text: &str) -> Value {
    let text = &portable(text);
    let mut b = Build { stack: vec![(json!({ "type": "doc", "version": 1 }), vec![], false)], marks: vec![], in_head: false };
    let mark = |b: &mut Build, m: Value| b.marks.push(m);
    for e in parse(text) {
        match e {
            Event::Start(t) => match t {
                Tag::Paragraph => b.open(json!({ "type": "paragraph" })),
                Tag::Heading { level, .. } => {
                    b.close_auto();
                    // Jira allows headings only at the top level; elsewhere a bold line says the same.
                    if b.stack.len() == 1 { b.open(json!({ "type": "heading", "attrs": { "level": match level { HeadingLevel::H1 => 1, HeadingLevel::H2 => 2, HeadingLevel::H3 => 3, HeadingLevel::H4 => 4, HeadingLevel::H5 => 5, HeadingLevel::H6 => 6 } } })); }
                    else { b.open(json!({ "type": "paragraph" })); }
                }
                Tag::BlockQuote(_) => { b.close_auto(); let k = if b.stack.len() == 1 { "blockquote" } else { "group" }; b.open(json!({ "type": k })); }
                Tag::CodeBlock(k) => {
                    let lang = match &k { CodeBlockKind::Fenced(l) => l.split_whitespace().next().unwrap_or("").to_string(), _ => String::new() };
                    b.open(if lang.is_empty() { json!({ "type": "codeBlock" }) } else { json!({ "type": "codeBlock", "attrs": { "language": lang } }) });
                }
                Tag::List(None) => b.open(json!({ "type": "bulletList" })),
                Tag::List(Some(n)) => b.open(json!({ "type": "orderedList", "attrs": { "order": n } })),
                Tag::Item => b.open(json!({ "type": "listItem" })),
                Tag::Table(_) => b.open(json!({ "type": "table" })),
                Tag::TableHead => { b.in_head = true; b.open(json!({ "type": "tableRow" })) }
                Tag::TableRow => b.open(json!({ "type": "tableRow" })),
                Tag::TableCell => { let k = if b.in_head { "tableHeader" } else { "tableCell" }; b.open(json!({ "type": k, "attrs": {} })) }
                Tag::Strong => mark(&mut b, json!({ "type": "strong" })),
                Tag::Emphasis => mark(&mut b, json!({ "type": "em" })),
                Tag::Strikethrough => mark(&mut b, json!({ "type": "strike" })),
                Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => mark(&mut b, if web_link(&dest_url) { json!({ "type": "link", "attrs": { "href": &*dest_url } }) } else { Value::Null }),
                _ => {}
            },
            Event::End(t) => match t {
                TagEnd::Strong | TagEnd::Emphasis | TagEnd::Strikethrough | TagEnd::Link | TagEnd::Image => { b.marks.pop(); }
                TagEnd::TableHead => { b.close(); b.in_head = false; }
                TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::BlockQuote(_) | TagEnd::CodeBlock | TagEnd::List(_) | TagEnd::Item | TagEnd::Table | TagEnd::TableRow | TagEnd::TableCell => b.close(),
                _ => {}
            },
            Event::Text(t) => {
                if b.kind() == "codeBlock" {
                    let t = t.strip_suffix('\n').unwrap_or(&t);
                    if !t.is_empty() { b.push(vec![json!({ "type": "text", "text": t })]); }
                } else {
                    let mut marks: Vec<Value> = vec![];
                    for m in &b.marks { if !m.is_null() && !marks.iter().any(|x| x["type"] == m["type"]) { marks.push(m.clone()); } }
                    b.push(inline(&t, &marks));
                }
            }
            // Jira lets code combine only with a link.
            Event::Code(t) => {
                let mut marks: Vec<Value> = b.marks.iter().filter(|m| m["type"] == "link").take(1).cloned().collect();
                marks.push(json!({ "type": "code" }));
                b.push(vec![json!({ "type": "text", "text": &*t, "marks": marks })]);
            }
            Event::HardBreak => b.push(vec![json!({ "type": "hardBreak" })]),
            Event::Rule => { b.close_auto(); if b.stack.len() == 1 { b.stack[0].1.push(json!({ "type": "rule" })); } }
            _ => {}
        }
    }
    b.close_auto();
    let (mut doc, kids, _) = b.stack.remove(0);
    doc["content"] = json!(kids);
    doc
}

/// Text -> ADF with no formatting (paragraphs, line breaks, mentions): the fallback if Jira refuses adf()'s document.
pub fn plain_adf(text: &str) -> Value {
    let text = &portable(text);
    let paras: Vec<Value> = text.split("\n\n").filter(|p| !p.trim().is_empty()).map(|p| {
        let mut c = vec![];
        for (n, line) in p.lines().enumerate() {
            if n > 0 { c.push(json!({ "type": "hardBreak" })); }
            c.extend(inline(line, &[]));
        }
        json!({ "type": "paragraph", "content": c })
    }).collect();
    json!({ "type": "doc", "version": 1, "content": paras })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mentions_and_breaks() {
        let d = adf("Hi [~accountid:712020:d186c773-7268-48b8-b1d6-9ee8e8999251] and [~5b10ac8d82e05b22cc7d4ef5]\nline two\n\nnext [not a tag] COULD_NOT_READ");
        let p = &d["content"][0]["content"];
        assert_eq!(p[0]["text"], "Hi ");
        assert_eq!(p[1]["attrs"]["id"], "712020:d186c773-7268-48b8-b1d6-9ee8e8999251");
        assert_eq!(p[3]["attrs"]["id"], "5b10ac8d82e05b22cc7d4ef5");
        assert_eq!(p[4]["type"], "hardBreak");
        assert_eq!(p[5]["text"], "line two");
        assert_eq!(d["content"][1]["content"][0]["text"], "next [not a tag] COULD_NOT_READ");
    }
    #[test]
    fn formatting() {
        let d = adf("## Title\n\n**bold `x.py`** and [link](https://a.b)\n- one\n  - two\n- `three`\n\n3. third\n\n```rust\nfn a() {}\n\nb\n```\n\n| A | B |\n|---|---|\n| 1 |  |\n\n---\n> quote");
        let c = d["content"].as_array().unwrap();
        let kinds: Vec<&str> = c.iter().map(|x| x["type"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["heading", "paragraph", "bulletList", "orderedList", "codeBlock", "table", "rule", "blockquote"]);
        assert_eq!(c[1]["content"][0], json!({ "type": "text", "text": "bold ", "marks": [{ "type": "strong" }] }));
        assert_eq!(c[1]["content"][1]["marks"], json!([{ "type": "code" }]));
        assert_eq!(c[1]["content"][3]["marks"][0]["attrs"]["href"], "https://a.b");
        assert_eq!(c[2]["content"][0]["content"][1]["type"], "bulletList");
        assert_eq!(c[3]["attrs"]["order"], 3);
        assert_eq!(c[4]["content"], json!([{ "type": "text", "text": "fn a() {}\n\nb" }]));
        assert_eq!(c[5]["content"][0]["content"][0]["type"], "tableHeader");
        assert_eq!(c[5]["content"][1]["content"][1]["content"][0]["type"], "paragraph");
        assert!(!d.to_string().contains("**"));
    }
    #[test]
    fn html_like_text_stays_visible() {
        assert_eq!(adf("use <T> here")["content"][0]["content"][0]["text"], "use <T> here");
        let h = storage("# H\n\n**b** <x> & y\nz\n\n- a");
        assert!(h.contains("<h1>H</h1>") && h.contains("<strong>b</strong> &lt;x&gt; &amp; y<br />") && h.contains("<li>a</li>"), "{h}");
    }
}

/// Text for others: links to files on this PC (Codex writes them) become the file's name, and paths into a ticket's worktree
/// become paths in the repository. They would be dead links that show the user's name and folders.
pub fn portable(text: &str) -> String {
    use once_cell::sync::Lazy;
    use regex::Regex;
    static LINK: Lazy<Regex> = Lazy::new(|| Regex::new(r"\[([^\]\n]+)\]\(<?(?:file:/*)?/?[A-Za-z]:[\\/][^)\n]*?(:\d+(?:[:-]\d+)*)?>?\)").unwrap());
    static TREE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?:file:/*)?\b[A-Za-z]:[\\/](?:[^\s`'\x22<>|*?()\[\]]+[\\/])*wt-[^\s`'\x22\\/<>|*?()\[\]]+[\\/]").unwrap());
    let t = LINK.replace_all(text, |c: &regex::Captures| {
        let name = c[1].trim_matches('`');
        let line = c.get(2).map(|m| m.as_str()).filter(|l| !name.ends_with(l)).unwrap_or("");
        format!("`{name}{line}`")
    });
    TREE.replace_all(&t, "").into_owned()
}

#[cfg(test)]
mod portable_tests {
    #[test]
    fn no_local_paths_go_out() {
        let p = super::portable;
        assert_eq!(p("Updated [slug.js](C:/Users/sam/w/wt-shop-1-cx/slug.js:2) and [`a b.ts`](<C:\\w\\a b.ts>)."), "Updated `slug.js:2` and `a b.ts`.");
        assert_eq!(p("See `D:\\code\\wt-shop-1\\web\\src\\a.ts` and D:/code/wt-shop-1-web/src/b.ts"), "See `web\\src\\a.ts` and src/b.ts");
        for same in ["[docs](https://a.io/x:1)", "Run it from C:/tools/x.exe", "ratio a:/b", "[x](src/a.ts)"] { assert_eq!(p(same), same); }
    }
}
