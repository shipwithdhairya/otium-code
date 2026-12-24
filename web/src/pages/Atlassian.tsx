import { useEffect, useMemo, useRef, useState } from 'react';
import DOMPurify from 'dompurify';
import { api, post, useApi, type AtlassianAccount, type Pipeline, type Thread, type AiAccount } from '../api';
import { More, clickable, Icon, act, toast, cap } from '../components/ui';
import { formatLeftovers } from '../components/markdown';
import { navigate } from '../App';
import { groupPages, type PageHit } from '../components/pageGroups';
import { useTable, TableBar, Pager, NoMatches, optionsOf } from '../components/table';

const JIRA_PAGE = 25;
const CONF_MAX = 1000;
const jqlText = (t: string) => t.replace(/\\/g, '\\\\').replace(/"/g, '\\"');
/** Adds conditions to a JQL query, before its ORDER BY. */
function narrow(jql: string, extra: string[]) {
  if (!extra.length) return jql;
  const m = /\s+ORDER\s+BY\s+.*$/i.exec(jql);
  const where = (m ? jql.slice(0, m.index) : jql).trim();
  const order = m ? m[0] : ' ORDER BY updated DESC';
  return `${where ? `(${where}) AND ` : ''}${extra.join(' AND ')}${order}`;
}

const clean = (html: string) => DOMPurify.sanitize(html || '', { ADD_ATTR: ['target'] });
const JQL_PRESETS = [
  { label: 'Assigned to Me', jql: 'assignee = currentUser() AND statusCategory != Done ORDER BY updated DESC' },
  { label: 'Reported by Me', jql: 'reporter = currentUser() ORDER BY updated DESC' },
  { label: 'Recently Updated', jql: 'updated >= -7d ORDER BY updated DESC' },
  { label: 'Watching', jql: 'watcher = currentUser() AND statusCategory != Done ORDER BY updated DESC' },
];

function JiraPane({ acc, rules, open }: { acc: AtlassianAccount; rules: Pipeline[]; open?: string }) {
  const [jql, setJql] = useState(JQL_PRESETS[0].jql);
  const [text, setText] = useState('');
  const [f, setF] = useState<Record<string, string>>({});
  const [issues, setIssues] = useState<any[]>([]);
  const [loading, setLoading] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [sel, setSel] = useState<string | null>(null);
  // Jira pages with tokens: tokens[n] opens page n (page 0 needs none).
  const [tokens, setTokens] = useState<(string | null)[]>([null]);
  const [page, setPage] = useState(0);
  const [total, setTotal] = useState<number | null>(null);
  const query = (base = jql, t = text, fv = f) => {
    const extra: string[] = [];
    if (t.trim()) {
      const key = /^[A-Za-z][A-Za-z0-9]+-\d+$/.test(t.trim());
      extra.push(key ? `(key = "${jqlText(t.trim().toUpperCase())}" OR text ~ "${jqlText(t.trim())}")` : `text ~ "${jqlText(t.trim())}*"`);
    }
    if (fv.status) extra.push(`statusCategory = "${fv.status}"`);
    if (fv.priority) extra.push(`priority = "${fv.priority}"`);
    if (fv.type) extra.push(`issuetype = "${fv.type}"`);
    if (fv.project) extra.push(`project = "${fv.project}"`);
    return narrow(base, extra);
  };
  const load = async (q: string, n: number, toks: (string | null)[]) => {
    setLoading(true); setErr(null);
    try {
      const r = await post(`/atlassian/${acc.id}/jira/search`, { jql: q, maxResults: JIRA_PAGE, nextPageToken: toks[n] ?? undefined });
      setIssues(r.issues); setPage(n);
      const next = [...toks.slice(0, n + 1)]; next[n + 1] = r.nextPageToken ?? null; setTokens(next);
    } catch (e: any) { setErr(e.message); setIssues([]); }
    setLoading(false);
  };
  const search = (base = jql, t = text, fv = f) => {
    const q = query(base, t, fv);
    setTotal(null);
    void post(`/atlassian/${acc.id}/jira/count`, { jql: q }).then((r) => setTotal(r.count ?? null)).catch(() => {});
    void load(q, 0, [null]);
  };
  useEffect(() => { setSel(open ?? null); search(); }, [acc.id]);
  useEffect(() => { if (open) setSel(open); }, [open]);
  // Filters apply at once; typed text waits for a pause.
  const typed = useRef(false);
  useEffect(() => { if (!typed.current) { typed.current = true; return; } const t = setTimeout(() => search(), 400); return () => clearTimeout(t); }, [text]);
  const setFilter = (k: string, v: string) => { const fv = { ...f, [k]: v }; setF(fv); search(jql, text, fv); };
  const active = !!text || Object.values(f).some(Boolean);
  const projects = [...new Set(issues.map((i) => i.project).filter(Boolean))].map((p) => ({ value: p, label: p }));
  if (f.project && !projects.some((p) => p.value === f.project)) projects.push({ value: f.project, label: f.project });
  return (
    <div className="split">
      <div className="left">
        <div className="col" style={{ padding: 10, gap: 6, borderBottom: '1px solid var(--line)' }}>
          <div className="row wrap" style={{ gap: 4 }}>
            {JQL_PRESETS.map((p) => <button key={p.label} className={`btn sm ${jql === p.jql ? '' : 'ghost'}`} onClick={() => { setJql(p.jql); search(p.jql); }}>{p.label}</button>)}
          </div>
          <TableBar compact q={text} setQ={setText} placeholder="Search Key or Text" values={f} setValue={setFilter} active={active}
            clear={() => { setText(''); setF({}); search(jql, '', {}); }}
            filters={[
              { key: 'status', label: 'States', options: [{ value: 'To Do', label: 'To Do' }, { value: 'In Progress', label: 'In Progress' }, { value: 'Done', label: 'Done' }] },
              { key: 'priority', label: 'Priorities', options: ['Highest', 'High', 'Medium', 'Low', 'Lowest'].map((p) => ({ value: p, label: p })) },
              { key: 'type', label: 'Types', options: ['Story', 'Task', 'Bug', 'Epic', 'Subtask'].map((p) => ({ value: p, label: p })) },
              { key: 'project', label: 'Projects', options: projects },
            ]} />
          <More title="Custom Search (JQL)"><div className="row">
            <input className="mono small grow" value={jql} onChange={(e) => setJql(e.target.value)} onKeyDown={(e) => e.key === 'Enter' && search()} placeholder="JQL" aria-label="JQL" />
            <button className="btn sm" onClick={() => search()}>{loading ? <span className="spinner" /> : 'Run'}</button>
          </div></More>
        </div>
        <div style={{ overflow: 'auto', flex: 1 }}>
          {err && <div className="error-box" style={{ margin: 10 }}>{err}</div>}
          {issues.map((i) => (
            <div key={i.key} className={`issue-row ${sel === i.key ? 'active' : ''}`} {...clickable(() => setSel(i.key))}>
              <div className="row">{i.typeIcon && <img src={i.typeIcon} width={14} height={14} alt="" />}<span className="mono small dim">{i.key}</span><span className="grow" /><span className="pill">{i.status}</span></div>
              <div className="ellipsis">{i.summary}</div>
              <div className="small muted">{i.priority} · {i.assignee ?? 'Unassigned'} · {new Date(i.updated).toLocaleDateString()}</div>
            </div>
          ))}
          {!loading && !issues.length && !err && (active ? <NoMatches clear={() => { setText(''); setF({}); search(jql, '', {}); }} /> : <div className="empty small">No Issues</div>)}
        </div>
        <Pager page={page} size={JIRA_PAGE} total={total} shown={issues.length} hasNext={!!tokens[page + 1]} loading={loading} setPage={(n) => void load(query(), n, tokens)} />
      </div>
      <div className="right">{sel ? <IssueView acc={acc} issueKey={sel} rules={rules} viaLink={sel === open} /> : <div className="empty">Select an Issue</div>}</div>
    </div>
  );
}

const fmtSize = (n: number) => n < 1024 ? `${n} B` : n < 1048576 ? `${(n / 1024).toFixed(0)} KB` : `${(n / 1048576).toFixed(1)} MB`;
const previews = new Map<string, Promise<string>>();
/** A Jira attachment as a data: URL (Jira files need your sign-in, so the app fetches them). Cached per session. */
function preview(accId: string, id: string, thumb = false) {
  const k = `${accId}:${id}:${thumb}`;
  if (!previews.has(k)) previews.set(k, api<{ url: string }>(`/atlassian/${accId}/jira/attachment/${id}${thumb ? '/thumbnail' : ''}`).then((r) => r.url).catch((e) => { previews.delete(k); throw e; }));
  return previews.get(k)!;
}
/** Any file on the site (Confluence attachments and page pictures) as a data: URL. */
function assetPreview(accId: string, url: string) {
  const k = `${accId}:url:${url}`;
  if (!previews.has(k)) previews.set(k, post<{ url: string }>(`/atlassian/${accId}/asset`, { url }).then((r) => r.url).catch((e) => { previews.delete(k); throw e; }));
  return previews.get(k)!;
}
const previewOf = (accId: string, a: any, thumb = false) => a.download ? assetPreview(accId, a.download) : preview(accId, a.id, thumb);
const openAttachment = (accId: string, a: { id: string; filename: string; download?: string }) =>
  act(async () => {
    const r = await post<{ revealed: boolean }>(a.download ? `/atlassian/${accId}/asset/open` : `/atlassian/${accId}/jira/attachment/${a.id}/open`, { filename: a.filename, url: a.download, key: a.id });
    if (r.revealed) toast('Saved. Programs and scripts are shown in their folder instead of opened.');
  });
const kindOf = (a: any) => String(a.mimeType).startsWith('image/') ? 'image'
  : /pdf|word|excel|sheet|presentation|powerpoint|text|csv|json|xml|markdown/.test(String(a.mimeType)) || /\.(pdf|docx?|xlsx?|pptx?|txt|csv|md|json|xml|log)$/i.test(a.filename) ? 'doc' : 'other';

function Attachments({ acc, items }: { acc: AtlassianAccount; items: any[] }) {
  const [big, setBig] = useState<{ url: string; name: string } | null>(null);
  const t = useTable(items, { text: (a) => `${a.filename} ${a.author ?? ''}`, pageSize: 12,
    filters: [{ key: 'kind', label: 'Types', options: [{ value: 'image', label: 'Images' }, { value: 'doc', label: 'Documents' }, { value: 'other', label: 'Other Files' }], match: (a, v) => kindOf(a) === v }] });
  if (!items.length) return null;
  return (
    <>
      <h3 style={{ marginTop: 24 }}>Attachments ({items.length})</h3>
      {<TableBar compact q={t.q} total={t.all.length} setQ={t.setQ} placeholder="Search Attachments" filters={t.filters} values={t.values} setValue={t.setValue} active={t.active} clear={t.clear} />}
      <div className="attach-grid">
        {t.rows.map((a) => <AttachmentTile key={a.id} acc={acc} a={a} onZoom={setBig} />)}
      </div>
      {!t.filtered.length && <NoMatches clear={t.clear} />}
      <div className="pager bare"><Pager page={t.page} size={t.size} total={t.filtered.length} shown={t.rows.length} setPage={t.setPage} /></div>
      {big && <div className="lightbox" onClick={() => setBig(null)} role="dialog" aria-label={big.name}><img src={big.url} alt={big.name} /><div className="lb-name">{big.name} · Click anywhere to close</div></div>}
    </>
  );
}

function AttachmentTile({ acc, a, onZoom }: { acc: AtlassianAccount; a: any; onZoom: (x: { url: string; name: string }) => void }) {
  const img = kindOf(a) === 'image';
  const [thumb, setThumb] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => { if (img) void previewOf(acc.id, a, a.size > 400_000).then(setThumb).catch(() => {}); }, [a.id]);
  const zoom = async () => { setBusy(true); try { onZoom({ url: await previewOf(acc.id, a), name: a.filename }); } catch (e: any) { toast(e.message, 'error'); } setBusy(false); };
  return (
    <div className="attach">
      <button className="attach-thumb" onClick={img ? zoom : () => openAttachment(acc.id, a)} title={img ? 'Preview' : 'Open'}>
        {img && thumb ? <img src={thumb} alt="" /> : <span className="attach-ext">{(a.filename.split('.').pop() || 'file').slice(0, 5).toUpperCase()}</span>}
        {busy && <span className="spinner" style={{ position: 'absolute' }} />}
      </button>
      <div className="col" style={{ gap: 2, minWidth: 0 }}>
        <span className="ellipsis small" title={a.filename} style={{ fontWeight: 500 }}>{a.filename}</span>
        <span className="small muted ellipsis">{[a.size != null ? fmtSize(a.size) : null, a.author, a.created ? new Date(a.created).toLocaleDateString() : null].filter(Boolean).join(' · ')}</span>
        <span className="row" style={{ gap: 4 }}><button className="btn sm ghost" onClick={() => openAttachment(acc.id, a)}><Icon name="external" size={12} />Open</button></span>
      </div>
    </div>
  );
}

/** Jira HTML with its pictures loaded through the app (their links need your sign-in). */
function JiraHtml({ acc, html, empty }: { acc: AtlassianAccount; html: string; empty?: string }) {
  const ref = useRef<HTMLDivElement>(null);
  const shown = useMemo(() => formatLeftovers(clean(html)), [html]);
  useEffect(() => {
    const el = ref.current; if (!el) return;
    el.querySelectorAll('img').forEach((img) => {
      const src = img.getAttribute('src') || '';
      const m = /\/(?:rest\/api\/\d+\/attachment\/(?:content|thumbnail)|secure\/(?:attachment|thumbnail))\/(\d+)/.exec(src);
      const onSite = src.startsWith('/') && !src.startsWith('//') || (() => { try { return new URL(src).host === new URL(acc.site_url).host; } catch { return false; } })();
      if (!m && !onSite) return;
      img.removeAttribute('src'); img.removeAttribute('srcset'); img.classList.add('jira-img');
      void (m ? preview(acc.id, m[1]) : assetPreview(acc.id, src)).then((u) => { img.src = u; }).catch(() => { img.alt = 'Image could not be loaded'; });
    });
  }, [html]);
  return <div ref={ref} className="rendered" data-acc={acc.id} dangerouslySetInnerHTML={{ __html: shown || (empty ? `<p class="muted">${empty}</p>` : '') }} />;
}

function Comments({ acc, items }: { acc: AtlassianAccount; items: any[] }) {
  const [newest, setNewest] = useState(true);
  const sorted = newest ? [...items].reverse() : items;
  const t = useTable(sorted, { text: (c) => `${c.author ?? ''} ${String(c.html).replace(/<[^>]+>/g, ' ')}`, pageSize: 10, id: String(newest),
    filters: [{ key: 'author', label: 'Authors', options: optionsOf(items, (c) => c.author), match: (c, v) => c.author === v }] });
  return (
    <>
      <div className="row" style={{ marginTop: 28 }}>
        <h3 style={{ margin: 0 }}>Comments ({items.length})</h3><span className="grow" />
        {items.length > 1 && <button className="btn sm ghost" onClick={() => setNewest(!newest)}>{newest ? 'Newest First' : 'Oldest First'}</button>}
      </div>
      {items.length > 0 && <div style={{ marginTop: 8 }}><TableBar compact q={t.q} total={t.all.length} setQ={t.setQ} placeholder="Search Comments" filters={t.filters} values={t.values} setValue={t.setValue} active={t.active} clear={t.clear} /></div>}
      <div className="col" style={{ marginTop: 8 }}>
        {t.rows.map((c: any) => (
          <div key={c.id} className="comment">
            <div className="small muted">{c.author ?? 'Someone'} · {new Date(c.created).toLocaleString()}</div>
            <JiraHtml acc={acc} html={c.html} />
          </div>
        ))}
        {!items.length && <div className="small muted">No Comments Yet</div>}
        {items.length > 0 && !t.filtered.length && <NoMatches clear={t.clear} />}
      </div>
      <div className="pager bare"><Pager page={t.page} size={t.size} total={t.filtered.length} shown={t.rows.length} setPage={t.setPage} /></div>
    </>
  );
}

function IssueView({ acc, issueKey, rules, viaLink }: { acc: AtlassianAccount; issueKey: string; rules: Pipeline[]; viaLink?: boolean }) {
  const issue = useApi<any>(`/atlassian/${acc.id}/jira/issue/${issueKey}`);
  const accounts = useApi<AiAccount[]>('/ai-accounts', ['accounts']);
  const myRules = rules.filter((r) => r.atlassian_account_id === acc.id);
  const [rule, setRule] = useState('');
  const [comment, setComment] = useState('');
  useEffect(() => setRule(myRules[0]?.id ?? ''), [acc.id, rules.length]);
  if (issue.error) return <div className="error-box" style={{ margin: 20 }}>{issue.error}</div>;
  const i = issue.data;
  if (!i) return <div className="empty"><span className="spinner" /></div>;

  const openThread = async () => {
    const t = await act(() => post<Thread>('/threads', rule
      // From a rule: its repo folder, cloud accounts, permission mode and AI account.
      ? { title: `${i.key}: ${i.summary}`.slice(0, 80), pipeline_id: rule }
      : { title: `${i.key}: ${i.summary}`.slice(0, 80), ai_account_id: accounts.data?.find((a) => !a.limited)?.id ?? null }));
    if (t) navigate('chat', t.id);
  };
  return (
    <div className="doc" data-view={`${acc.id}/jira/${i.key}`}>
      {viaLink && <BackButton />}
      <div className="row small muted"><span className="mono">{i.key}</span> · {i.type} · {i.priority} · <span className="pill">{i.status}</span><span className="grow" /><a href={i.url} target="_blank" rel="noreferrer" className="row" data-external><Icon name="external" size={13} />Open in Jira</a></div>
      <h1>{i.summary}</h1>
      <dl className="issue-meta">
        <div><dt>Assignee</dt><dd>{i.assignee ?? 'Unassigned'}</dd></div>
        <div><dt>Reporter</dt><dd>{i.reporter ?? '—'}</dd></div>
        <div><dt>Created</dt><dd>{i.created ? new Date(i.created).toLocaleString() : '—'}</dd></div>
        <div><dt>Updated</dt><dd>{i.updated ? new Date(i.updated).toLocaleString() : '—'}</dd></div>
        {i.due && <div><dt>Due</dt><dd>{new Date(i.due).toLocaleDateString()}</dd></div>}
        {i.parent && <div><dt>Parent</dt><dd><span className="mono">{i.parent}</span>{i.parentSummary ? ` · ${i.parentSummary}` : ''}</dd></div>}
        {!!i.labels?.length && <div><dt>Labels</dt><dd>{i.labels.map((l: string) => <span key={l} className="pill" style={{ marginRight: 4 }}>{l}</span>)}</dd></div>}
        {!!i.components?.length && <div><dt>Components</dt><dd>{i.components.join(', ')}</dd></div>}
        {!!i.fixVersions?.length && <div><dt>Fix Versions</dt><dd>{i.fixVersions.join(', ')}</dd></div>}
      </dl>
      <div className="card" style={{ margin: '14px 0', padding: 12 }}>
        <div className="row wrap">
          <Icon name="bot" />
          <b>Hand to an Agent</b>
          <select value={rule} onChange={(e) => setRule(e.target.value)} className="grow" style={{ maxWidth: 280 }}>
            {!myRules.length && <option value="">No Project Uses This Atlassian Account</option>}
            {myRules.map((r) => <option key={r.id} value={r.id}>{r.label}</option>)}
          </select>
          <button className="btn primary sm" disabled={!rule} onClick={() => act(() => post('/jobs/manual', { pipeline_id: rule, issue_key: i.key }), 'Added to planner')}><Icon name="planner" size={13} />Add to Planner</button>
          <button className="btn sm" onClick={openThread}><Icon name="chat" size={13} />Discuss in a Thread</button>
        </div>
        {!myRules.length && <div className="hint" style={{ marginTop: 6 }}>Create a project in <a href="#/graph">Projects</a> that uses this Atlassian account, an AI account and a project directory.</div>}
      </div>
      <JiraHtml acc={acc} html={i.descriptionHtml} empty="No Description" />
      <Attachments acc={acc} items={i.attachments ?? []} />
      <IssueList acc={acc} title="Subtasks" items={i.subtasks ?? []} />
      <IssueList acc={acc} title="Linked Issues" items={i.links ?? []} />
      <Comments acc={acc} items={i.comments} />
      <div className="col" style={{ marginTop: 10 }}>
        <textarea rows={3} placeholder="Add a Comment…" value={comment} onChange={(e) => setComment(e.target.value)} />
        <div><button className="btn sm" disabled={!comment.trim()} onClick={async () => { const ok = await act(() => post(`/atlassian/${acc.id}/jira/issue/${i.key}/comment`, { text: comment }), 'Comment added'); if (ok !== undefined) { setComment(''); void issue.reload(); } }}>Comment</button></div>
      </div>
    </div>
  );
}

function ConfluencePane({ acc, open }: { acc: AtlassianAccount; open?: string }) {
  const [q, setQ] = useState('');
  const [space, setSpace] = useState('');
  const [found, setFound] = useState<{ list: PageHit[]; total: number; text: string } | null>(null);
  const [loading, setLoading] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [page, setPage] = useState<string | null>(open ?? null);
  // The groups the user opened or closed. The rest: open while searching, or if they hold the page shown first.
  const [flipped, setFlipped] = useState<Record<string, boolean>>({});
  const last = useRef(0);
  const more = !!found && found.total > found.list.length;
  const spaces = useApi<any[]>(more || space ? `/atlassian/${acc.id}/confluence/spaces` : null);
  const run = async () => {
    const n = ++last.current, text = q.trim(), parts = ['type in (page, blogpost)'];
    if (space) parts.push(`space = "${space}"`);
    if (text) parts.push(`text ~ "${text.replace(/\\/g, '\\\\').replace(/"/g, '\\"')}"`);
    setLoading(true); setErr(null);
    try {
      const r = await post<any>(`/atlassian/${acc.id}/confluence/search`, { cql: `${parts.join(' AND ')} ORDER BY lastmodified DESC`, limit: CONF_MAX });
      if (n === last.current) { setFound({ list: r.results, total: r.total ?? r.results.length, text }); setFlipped({}); }
    } catch (e: any) { if (n === last.current) setErr(e.message); }
    if (n === last.current) setLoading(false);
  };
  const first = useRef(true);
  useEffect(() => { if (first.current) { first.current = false; void run(); return; } const t = setTimeout(run, 400); return () => clearTimeout(t); }, [q, space]);
  useEffect(() => { if (open) setPage(open); }, [open]);
  const groups = useMemo(() => groupPages(found?.list ?? []), [found]);
  const heads = groups.filter((s) => s.groups[0].num).length > 0 && groups.length > 1;
  return (
    <div className="split pages">
      <div className="left">
        <div className="col" style={{ padding: 10, gap: 6, borderBottom: '1px solid var(--line)' }}>
          <div className="row"><input className="grow" placeholder="Search Pages" aria-label="Search Pages" value={q} onChange={(e) => setQ(e.target.value)} />{loading && <span className="spinner" />}</div>
          {(more || space) && <select aria-label="Space" value={space} onChange={(e) => setSpace(e.target.value)}>
            <option value="">All Spaces</option>
            {spaces.data?.map((s) => <option key={s.id} value={s.key}>{s.name}</option>)}
          </select>}
        </div>
        <div style={{ overflow: 'auto', flex: 1 }}>
          {err && <div className="error-box" style={{ margin: 10 }}>{err}</div>}
          {groups.map((s) => (
            <section key={s.space}>
              {heads && !!s.groups[0].num && <h2 className="pg-space">{s.space}</h2>}
              {s.groups.map((g) => {
                const isOpen = flipped[g.key] ?? (!!found?.text || g.pages.some((p) => p.id === open));
                return (
                  <div key={g.key} className="pg">
                    <button className="pg-head" aria-expanded={isOpen} onClick={() => setFlipped({ ...flipped, [g.key]: !isOpen })}>
                      <Icon name={isOpen ? 'down' : 'right'} size={13} />{g.num && <span className="num">{g.num}</span>}<span className="grow">{g.name}</span><span className="small muted">{g.pages.length}</span>
                    </button>
                    {isOpen && g.pages.map((p) => <button key={p.id} className={`pg-page${g.num ? '' : ' flat'}${page === p.id ? ' active' : ''}`} aria-current={page === p.id || undefined} onClick={() => setPage(p.id)}>{p.label}</button>)}
                  </div>
                );
              })}
            </section>
          ))}
          {more && <div className="small muted" style={{ padding: 12 }}>The {found!.list.length} pages changed last. Search or choose a space for the others.</div>}
          {!loading && !err && found && !found.list.length && <div className="empty small">No Pages</div>}
        </div>
      </div>
      <div className="right">{page ? <PageView acc={acc} id={page} viaLink={page === open} /> : <div className="empty">Select a Page</div>}</div>
    </div>
  );
}

/** Subtasks or linked issues of a ticket: searchable, filterable by status and relation, paged. Keys open in the app. */
function IssueList({ acc, title, items }: { acc: AtlassianAccount; title: string; items: any[] }) {
  const t = useTable(items, { text: (x) => `${x.key} ${x.summary ?? ''} ${x.relation ?? ''}`, pageSize: 10, filters: [
    { key: 'status', label: 'Statuses', options: optionsOf(items, (x) => x.status), match: (x, v) => x.status === v },
    ...(items.some((x) => x.relation) ? [{ key: 'relation', label: 'Relations', options: optionsOf(items, (x) => x.relation, cap), match: (x: any, v: string) => x.relation === v }] : []),
  ] });
  if (!items.length) return null;
  return (
    <>
      <h3 style={{ marginTop: 24 }}>{title} ({items.length})</h3>
      <TableBar compact q={t.q} total={t.all.length} setQ={t.setQ} placeholder={`Search ${title}`} filters={t.filters} values={t.values} setValue={t.setValue} active={t.active} clear={t.clear} />
      <div className="card">
        {t.rows.map((x: any, n: number) => (
          <div key={x.key + n} className="list-item">
            {x.relation && <span className="small muted" style={{ minWidth: 110 }}>{cap(x.relation)}</span>}
            <a className="mono small" href={`#/atlassian/${acc.id}/jira/${x.key}`}>{x.key}</a>
            <span className="grow ellipsis">{x.summary}</span><span className="pill">{x.status}</span>
          </div>
        ))}
        {!t.filtered.length && <NoMatches clear={t.clear} />}
        <Pager page={t.page} size={t.size} total={t.filtered.length} shown={t.rows.length} setPage={t.setPage} />
      </div>
    </>
  );
}

function BackButton() {
  return <button className="btn sm ghost" style={{ marginBottom: 8 }} onClick={() => history.back()}><Icon name="up" size={12} />Back</button>;
}

function PageView({ acc, id, viaLink }: { acc: AtlassianAccount; id: string; viaLink?: boolean }) {
  const p = useApi<any>(`/atlassian/${acc.id}/confluence/page/${id}`);
  if (p.error) return <div className="doc">{viaLink && <BackButton />}<div className="error-box">{p.error}</div></div>;
  if (!p.data) return <div className="empty"><span className="spinner" /></div>;
  const d = p.data;
  return (
    <div className="doc" data-view={`${acc.id}/confluence/${id}`}>
      {viaLink && <BackButton />}
      <div className="row small muted">
        <span>{d.kind === 'blogposts' ? 'Blog Post' : 'Page'} · Version {d.version}{d.updated ? ` · Updated ${new Date(d.updated).toLocaleString()}` : ''}</span>
        <span className="grow" /><a href={d.url} target="_blank" rel="noreferrer" className="row" data-external><Icon name="external" size={13} />Open in Confluence</a>
      </div>
      <h1>{d.title}</h1>
      <JiraHtml acc={acc} html={d.html} empty="This page is empty" />
      <Attachments acc={acc} items={d.attachments ?? []} />
      <Comments acc={acc} items={d.comments ?? []} />
    </div>
  );
}

function TasksPane({ acc }: { acc: AtlassianAccount }) {
  const tasks = useApi<any[]>(`/atlassian/${acc.id}/confluence/tasks`);
  const now = Date.now(), week = now + 7 * 864e5;
  const t = useTable(tasks.data, {
    text: (x) => `${x.text} ${x.pageId ?? ''}`, pageSize: 20,
    filters: [{ key: 'due', label: 'Due Dates', options: [{ value: 'overdue', label: 'Overdue' }, { value: 'week', label: 'Due This Week' }, { value: 'later', label: 'Due Later' }, { value: 'none', label: 'No Due Date' }],
      match: (x, v) => v === 'none' ? !x.dueAt : !!x.dueAt && (v === 'overdue' ? x.dueAt < now : v === 'week' ? x.dueAt >= now && x.dueAt <= week : x.dueAt > week) }],
  });
  return (
    <div className="page-body">
      {tasks.error && <div className="error-box">{tasks.error}</div>}
      <div className="card">
        {!!tasks.data && <TableBar q={t.q} total={t.all.length} setQ={t.setQ} placeholder="Search Tasks" filters={t.filters} values={t.values} setValue={t.setValue} active={t.active} clear={t.clear} />}
        {t.rows.map((x) => (
          <div key={x.id} className="list-item">
            <Icon name="check" />
            <div className="grow">{x.text}<div className="small muted">{x.dueAt ? `Due ${new Date(x.dueAt).toLocaleDateString()} · ` : ''}Page {x.pageId}</div></div>
            {x.pageId && <a className="btn sm ghost" target="_blank" rel="noreferrer" href={`${acc.site_url}/wiki/pages/viewpage.action?pageId=${x.pageId}`}><Icon name="external" size={13} /></a>}
          </div>
        ))}
        {tasks.data && !tasks.data.length && <div className="empty small">No open Confluence tasks assigned to you</div>}
        {!!tasks.data?.length && !t.filtered.length && <NoMatches clear={t.clear} />}
        {!tasks.data && !tasks.error && <div className="empty"><span className="spinner" /></div>}
        <Pager page={t.page} size={t.size} total={t.filtered.length} shown={t.rows.length} setPage={t.setPage} />
      </div>
    </div>
  );
}

export default function Atlassian({ arg }: { arg?: string }) {
  // #/atlassian/<account>/<jira|confluence>/<KEY or page id> opens a ticket or page directly (links inside tickets and pages).
  const [linkAcc, linkTab, linkId] = (arg ?? '').split('/');
  const accounts = useApi<AtlassianAccount[]>('/atlassian', ['accounts']);
  const rules = useApi<Pipeline[]>('/pipelines', ['graph']);
  const [accId, setAccId] = useState<string>(() => localStorage.getItem('atl.acc') || '');
  const [tab, setTab] = useState<'jira' | 'confluence' | 'tasks'>('jira');
  useEffect(() => {
    if (!linkAcc) return;
    setAccId(linkAcc);
    if (linkTab === 'jira' || linkTab === 'confluence') setTab(linkTab);
  }, [arg]);
  const acc = accounts.data?.find((a) => a.id === accId) ?? accounts.data?.[0];
  useEffect(() => { if (acc) localStorage.setItem('atl.acc', acc.id); }, [acc?.id]);

  return (
    <div className="page">
      <div className="page-head">
        <h1>Jira & Confluence</h1>
        {accounts.data && accounts.data.length > 0 && (
          <select value={acc?.id} onChange={(e) => setAccId(e.target.value)}>
            {accounts.data.map((a) => <option key={a.id} value={a.id}>{a.label}{accounts.data!.some((x) => x.id !== a.id && x.label === a.label) ? ` (${a.site_url.replace('https://', '')})` : ''}</option>)}
          </select>
        )}
        <div className="tabs" style={{ border: 0, padding: 0 }}>
          {(['jira', 'confluence', 'tasks'] as const).map((t) => <button key={t} className={tab === t ? 'active' : ''} onClick={() => setTab(t)}>{t === 'jira' ? 'Jira' : t === 'confluence' ? 'Confluence' : 'My Confluence Tasks'}</button>)}
        </div>
      </div>
      <div style={{ flex: 1, minHeight: 0 }}>
        {!acc ? (
          <div className="empty">No Atlassian account yet. <a href="#/connections">Connect One →</a></div>
        ) : tab === 'jira' ? <JiraPane key={acc.id} acc={acc} rules={rules.data ?? []} open={linkAcc === acc.id && linkTab === 'jira' ? linkId : undefined} />
          : tab === 'confluence' ? <ConfluencePane key={acc.id} acc={acc} open={linkAcc === acc.id && linkTab === 'confluence' ? linkId : undefined} />
          : <TasksPane key={acc.id} acc={acc} />}
      </div>
    </div>
  );
}
