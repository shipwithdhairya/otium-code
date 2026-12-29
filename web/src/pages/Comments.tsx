import { useState } from 'react';
import { post, useApi, timeAgo } from '../api';
import { act } from '../components/ui';
import { Markdown, hidesText } from '../components/markdown';

type Line = { n: number; t: string; on: boolean };
type Item = { id: string; issue_key: string; title: string | null; project: string; kind: 'pr_comment' | 'jira_comment'; url: string | null; repo: string | null; pr_id: string | null; outside: boolean; author: string | null; created: string; text: string; path?: string | null; line?: number | null; code: Line[] | null };
type List = { items: Item[]; back: boolean };

const site = (c: Item) => c.kind === 'jira_comment' ? 'Jira' : /bitbucket/i.test(c.url ?? '') ? 'Bitbucket' : /gitlab/i.test(c.url ?? '') ? 'GitLab' : /github/i.test(c.url ?? '') ? 'GitHub' : 'Browser';
const initials = (name: string) => name.split(/[\s._-]+/).filter(Boolean).slice(0, 2).map((w) => [...w][0].toUpperCase()).join('') || '?';

/** New comments, one at a time. An agent starts on one only after Start Work. */
export default function Comments() {
  const list = useApi<List>('/comments', ['comments', 'jobs']);
  const [later, setLater] = useState<string[]>([]);
  const [done, setDone] = useState(0);
  const [busy, setBusy] = useState(false);
  if (!list.data) return <div className="page"><div className="page-head"><h1>Comments</h1></div><div className="empty"><span className="spinner" /></div></div>;

  const { items, back } = list.data;
  // Put off comments come after the others, in the order they were put off.
  const order = [...items.filter((c) => !later.includes(c.id)), ...later.flatMap((id) => items.filter((c) => c.id === id))];
  const c = order[0];
  const total = done + items.length;

  const run = async (f: () => Promise<unknown>) => { setBusy(true); try { await f(); await list.reload(); } finally { setBusy(false); } };
  const decide = (what: 'work' | 'none') => run(async () => { if (await act(() => post(`/comments/${c.id}/${what}`))) setDone((n) => n + 1); });
  const goBack = () => run(async () => {
    const r = await act(() => post<{ id: string }>('/comments/undo'));
    if (!r) return;
    setDone((n) => Math.max(0, n - 1));
    // Shown first again, whatever else waits.
    setLater((l) => [...new Set([...items.map((x) => x.id).filter((id) => !l.includes(id)), ...l])].filter((id) => id !== r.id));
  });
  const goBackButton = <button className="btn ghost" disabled={!back || busy} title={back ? 'Take back your last decision' : 'Nothing to take back'} onClick={goBack}>Go Back</button>;

  return (
    <div className="page">
      <div className="page-head"><h1>Comments</h1>{items.length > 0 && <span className="sub">{items.length} Waiting for You</span>}</div>
      <div className="page-body cm-page">
        {!c && <div className="cm-none"><h2>No New Comments</h2><span className="muted">Comments on your tickets and pull requests show up here first.</span>{back && goBackButton}</div>}
        {c && <div className="cm">
          {total > 1 && <div className="cm-steps" aria-label={`Comment ${done + 1} of ${total}`}>{total <= 30 && Array.from({ length: total }, (_, n) => <i key={n} className={n < done ? 'done' : n === done ? 'now' : ''} />)}<span className="small muted">{done + 1} of {total}</span></div>}
          <div className="card cm-card" key={c.id} aria-live="polite">
            <div className="row" style={{ gap: 10 }}>
              <span className="cm-face" aria-hidden="true">{initials(c.author ?? '')}</span>
              <div className="grow" style={{ minWidth: 0 }}>
                <div style={{ fontWeight: 600 }}>{c.author ?? 'Someone'}</div>
                <div className="small muted ellipsis">{[c.kind === 'jira_comment' ? 'Jira' : `PR ${c.pr_id ? `#${c.pr_id} ` : ''}in ${c.repo ?? 'a repository'}`, timeAgo(Date.parse(c.created))].filter(Boolean).join(' · ')}</div>
              </div>
              {c.outside && <span className="pill warn" title="Anyone can comment on a public repository">Not on Your Team</span>}
            </div>
            {/* What you approve is what the agent gets, so nothing of it may stay hidden. */}
            {hidesText(c.text) ? <div className="cm-text long raw">{c.text}</div>
              : <Markdown className={`cm-text${c.text.length > 260 || /\n|```/.test(c.text.trim()) ? ' long' : ''}`} text={c.text || '(empty comment)'} />}
            {c.path && <div className="cm-code">
              <div className="muted">{c.path}{c.line && !c.code ? `:${c.line}` : ''}</div>
              {c.code?.map((l) => <div key={l.n} className={l.on ? 'on' : ''}><span>{l.n}</span>{l.t}</div>)}
            </div>}
            <div className="cm-ticket"><b>{c.issue_key}</b> {c.title}</div>
          </div>
          <div className="cm-pick">
            <button className="btn" disabled={busy} onClick={() => decide('none')}>No Action</button>
            <button className="btn primary" disabled={busy} onClick={() => decide('work')}>Start Work</button>
          </div>
          <div className="row wrap" style={{ justifyContent: 'center' }}>
            {goBackButton}
            <button className="btn ghost" disabled={busy || items.length < 2} onClick={() => setLater((l) => [...l.filter((id) => id !== c.id), c.id])}>Decide Later</button>
            {c.url && <a className="btn ghost" href={c.url} target="_blank" rel="noreferrer" data-external>Open in {site(c)}</a>}
          </div>
        </div>}
      </div>
    </div>
  );
}
