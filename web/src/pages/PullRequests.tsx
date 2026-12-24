import { useEffect, useRef, useState } from 'react';
import { api, post, useApi, timeAgo, type PullRequest } from '../api';
import { Icon, act } from '../components/ui';
import { Markdown } from '../components/markdown';
import { navigate } from '../App';
import { useTable, TableBar, Pager, NoMatches, optionsOf, type FilterDef } from '../components/table';
import { ResolveConflicts } from '../components/branches';
import { reviewPath } from './Review';

const STATE_LABEL: Record<string, string> = { open: 'Open', merged: 'Merged', declined: 'Declined', closed: 'Closed', superseded: 'Superseded' };
const STATE_CLASS: Record<string, string> = { open: 'accent', merged: 'ok', declined: 'err', closed: 'err' };
type Comment = { id: string; author: string; body: string; path?: string | null; line?: number | null; created: string; agentdeck?: boolean };

function Comments({ prKey }: { prKey: string }) {
  const [list, setList] = useState<Comment[] | null>(null);
  const [err, setErr] = useState('');
  if (list === null && !err) void api<Comment[]>('/prs/comments', { method: 'POST', body: { key: prKey } }).then(setList).catch((e) => setErr(String(e?.message ?? e)));
  if (err) return <div className="small" style={{ color: 'var(--err)', padding: '6px 0' }}>{err}</div>;
  if (!list) return <div className="small muted" style={{ padding: '6px 0' }}><span className="spinner" /> Loading Comments…</div>;
  if (!list.length) return <div className="small muted" style={{ padding: '6px 0' }}>No comments yet.</div>;
  return (
    <div className="pr-comments">
      {list.map((c) => (
        <div key={c.id} className={`pr-comment${c.agentdeck ? ' mine' : ''}`}>
          <div className="row small"><b>{c.author}</b>{c.path && <span className="mono muted ellipsis">{c.path}{c.line ? `:${c.line}` : ''}</span>}<span className="grow" /><span className="muted">{timeAgo(Date.parse(c.created))}</span></div>
          <Markdown className="pr-body" text={c.body} />
        </div>
      ))}
    </div>
  );
}

/** The one thing to know about a pull request now: what stops it, or that nothing does. */
function status(pr: PullRequest): [string, string, string] {
  if (pr.state !== 'open') return [STATE_LABEL[pr.state] ?? pr.state, STATE_CLASS[pr.state] ?? '', ''];
  if (pr.build_state === 'failed') return ['Build Failed', 'err', pr.build_name ?? ''];
  if (pr.ready) return ['Ready to Merge', 'ok', 'Approved, nothing unread, and no build is failing or running'];
  if (pr.build_state === 'running') return ['Building', '', pr.build_name ?? ''];
  if (pr.approved) return ['Approved', 'ok', pr.approvers ? `Approved by ${pr.approvers}` : ''];
  return ['Awaiting Approval', 'warn', pr.build_state === 'passed' ? 'The build passed' : ''];
}
const BUILD: Record<string, string> = { failed: 'Build Failed', running: 'Building', passed: 'Build Passed' };

function PrRow({ pr, onRead }: { pr: PullRequest; onRead: () => void }) {
  const [open, setOpen] = useState(false);
  const unread = pr.unread ?? 0;
  const ours = pr.origin === 'agentdeck';
  const ticket = ours && pr.state === 'open' ? pr.pipeline_id : null;
  const [label, tone, why] = status(pr);
  const resolve = ticket && <ResolveConflicts pipelineId={ticket} issueKey={pr.issue_key} approved={pr.approved} />;
  return (
    <div className={`pr-row${unread ? ' unread' : ''}`}>
      <div className="row wrap" style={{ gap: 10 }}>
        <button className="btn ghost icon sm" aria-expanded={open} aria-label={open ? 'Hide Comments' : 'Show Comments'} title={open ? 'Hide Details and Comments' : 'Show Details and Comments'} onClick={() => { if (!open && unread) { onRead(); void act(() => post('/prs/read', { key: pr.key })); } setOpen(!open); }}><Icon name={open ? 'down' : 'right'} size={13} /></button>
        <div className="col" style={{ gap: 2, minWidth: 0, flex: '1 1 200px' }}>
          <span className="ellipsis" style={{ fontWeight: 500 }} title={pr.title}>{pr.title}</span>
          <span className="small muted ellipsis">{[`${pr.repo ?? 'Repo'}${pr.pr_id ? ` #${pr.pr_id}` : ''}`, ours ? 'Otium Code' : pr.author ?? 'Someone', `${pr.comments ?? 0} Comment${pr.comments === 1 ? '' : 's'}`].join(' · ')}</span>
        </div>
        {unread > 0 && <span className="pill err" title="New comments. Open the row to read them.">{unread} New</span>}
        {label === 'Build Failed' && pr.build_url ? <a className="pill err" href={pr.build_url} target="_blank" rel="noreferrer" title={why || 'Open the Build'}>{label}</a> : <span className={`pill ${tone}`} title={why}>{label}</span>}
        {resolve}
        {ticket && <button className="btn sm ghost icon" title="Changes" aria-label="Changes" onClick={() => navigate('review', reviewPath(ticket, pr.issue_key))}><Icon name="doc" size={14} /></button>}
        {pr.thread_id && <button className="btn sm ghost icon" title="Thread" aria-label="Thread" onClick={() => navigate('chat', pr.thread_id!)}><Icon name="chat" size={14} /></button>}
        {pr.pr_url && <a className="btn sm" href={pr.pr_url} target="_blank" rel="noreferrer" data-external><Icon name="external" size={13} />Open PR</a>}
      </div>
      {open && <>
        <div className="pr-more small muted">
          <span>{pr.project ?? 'Deleted Project'}</span>
          {pr.branch && <span className="mono">{pr.branch}{pr.base && ` → ${pr.base}`}</span>}
          {pr.state === 'open' && <span>{pr.approved ? `Approved${pr.approvers ? ` by ${pr.approvers}` : ''}` : 'Awaiting Approval'}</span>}
          {pr.state === 'open' && pr.build_state && BUILD[pr.build_state] && <span>{BUILD[pr.build_state]}</span>}
          {pr.last_author && pr.last_comment_at && <span>Last Comment: {pr.last_author}, {timeAgo(Date.parse(pr.last_comment_at))}</span>}
        </div>
        <Comments prKey={pr.key} />
      </>}
    </div>
  );
}

const WHOSE = 'agentdeck.prs';
export default function PullRequests() {
  const prs = useApi<PullRequest[]>('/prs', ['prs', 'jobs']);
  const problems = useApi<string[]>('/prs/problems', ['prs']).data ?? [];
  const [busy, setBusy] = useState(false);
  // New comments come first when the list is made. After that every row keeps its place, so reading one doesn't move it.
  const order = useRef<string[]>([]);
  const readHere = useRef(new Set<string>());
  const [mine, setMine] = useState(localStorage.getItem(WHOSE) === 'mine');
  const rows = prs.data ?? [];
  order.current = [...rows.map((p) => p.key).filter((k) => !order.current.includes(k)), ...order.current];
  const all = rows.filter((p) => !mine || p.mine).sort((a, b) => order.current.indexOf(a.key) - order.current.indexOf(b.key));
  const sortAgain = () => { order.current = []; readHere.current.clear(); };
  const filters: FilterDef<PullRequest>[] = [
    { key: 'state', label: 'States', options: [{ value: 'open', label: 'Pending Merge' }, ...optionsOf(all, (p) => (p.state === 'open' ? null : p.state), (v) => STATE_LABEL[v] ?? v)], match: (p, v) => p.state === v },
    { key: 'now', label: 'Statuses', options: [{ value: 'new', label: 'New Comments' }, { value: 'ready', label: 'Ready to Merge' }, { value: 'failed', label: 'Build Failed' }, { value: 'approved', label: 'Approved' }, { value: 'waiting', label: 'Awaiting Approval' }],
      match: (p, v) => (v === 'new' ? (p.unread ?? 0) > 0 || readHere.current.has(p.key) : v === 'ready' ? !!p.ready : v === 'failed' ? p.build_state === 'failed' : (v === 'approved') === !!p.approved) },
    { key: 'origin', label: 'Opened By', options: [{ value: 'agentdeck', label: 'Otium Code' }, ...optionsOf(all.filter((p) => p.origin === 'other'), (p) => p.author)],
      match: (p, v) => (v === 'agentdeck' ? p.origin === 'agentdeck' : p.origin === 'other' && p.author === v) },
    { key: 'repo', label: 'Repos', options: optionsOf(all, (p) => p.repo), match: (p, v) => p.repo === v },
    { key: 'project', label: 'Projects', options: optionsOf(all, (p) => p.project), match: (p, v) => p.project === v },
  ];
  const t = useTable(all, { text: (p) => `${p.title} #${p.pr_id} ${p.issue_key} ${p.repo ?? ''} ${p.branch ?? ''} ${p.project ?? ''} ${p.last_author ?? ''}`, filters, pageSize: 20, id: 'prs' });
  useEffect(() => t.setValue('state', 'open'), []); // pending merges first; the States filter shows the rest
  const open = all.filter((p) => p.state === 'open');
  const unread = open.reduce((n, p) => n + (p.unread ?? 0), 0);
  return (
    <div className="page">
      <div className="page-head">
        <h1>Pull Requests</h1>
        <div className="tabs" style={{ border: 0, padding: 0 }}>
          {[false, true].map((m) => <button key={String(m)} className={mine === m ? 'active' : ''} aria-pressed={mine === m} onClick={() => { localStorage.setItem(WHOSE, m ? 'mine' : 'all'); setMine(m); t.setPage(0); }}>{m ? 'Created by Me' : 'All'}</button>)}
        </div>
        <span className="sub">{open.length} Pending Merge{unread ? ` · ${unread} New Comment${unread === 1 ? '' : 's'}` : ''}</span>
        <span className="grow" />
        {unread > 0 && <button className="btn" onClick={() => { sortAgain(); void act(() => (mine ? Promise.all(all.filter((p) => p.unread).map((p) => post('/prs/read', { key: p.key }))) : post('/prs/read', {}))); }}>Mark All Read</button>}
        <button className="btn" disabled={busy} onClick={async () => { setBusy(true); sortAgain(); await act(() => post('/prs/refresh'), 'Checked pull requests'); setBusy(false); }}>
          {busy ? <span className="spinner" /> : <Icon name="refresh" size={14} />}Check Now
        </button>
      </div>
      <div className="page-body col" style={{ gap: 12 }}>
        {!!problems.length && (
          <div className="warn-box small col" style={{ gap: 4 }}>
            <b>Some pull requests can't be read</b>
            {problems.map((x) => <span key={x}>{x}</span>)}
            <span>Add your Bitbucket account in <a href="#/connections">Connections</a> (Git Accounts) or on a repo in <a href="#/graph">Projects</a>, then press Check Now.</span>
          </div>
        )}
        <div className="card">
          <TableBar q={t.q} total={open.length === all.length ? all.length : undefined} setQ={t.setQ} placeholder="Search Ticket, Title, Repo or Branch" filters={t.filters} values={t.values} setValue={t.setValue} active={!!t.q || Object.entries(t.values).some(([k, v]) => v && !(k === 'state' && v === 'open'))} clear={t.clear} />
          {t.rows.map((p) => <PrRow key={p.key} pr={p} onRead={() => readHere.current.add(p.key)} />)}
          {!all.length && <div className="empty small" style={{ padding: 16 }}>{prs.loading ? 'Loading…' : mine ? 'No pull requests created by you.' : 'No pull requests found. Open PRs in your projects\' repos show up here after a check.'}</div>}
          {!!all.length && !t.rows.length && <NoMatches clear={t.clear} />}
          <Pager page={t.page} size={t.size} total={t.filtered.length} shown={t.rows.length} setPage={t.setPage} />
        </div>
      </div>
    </div>
  );
}
