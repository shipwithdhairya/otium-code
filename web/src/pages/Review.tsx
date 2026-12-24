import { useEffect, useMemo, useRef, useState } from 'react';
import { api, del, post, useApi } from '../api';
import { Icon, Modal, act, toast } from '../components/ui';
import { Markdown } from '../components/markdown';
import { navigate } from '../App';

type FileChange = { path: string; old_path: string | null; blob: string; status: 'added' | 'modified' | 'deleted' | 'renamed'; binary: boolean; additions: number; deletions: number };
type RepoChange = { repo_id: string; label: string; base: string; worktree: string; pr_url: string | null; pr_state: string | null; from?: string; tree?: string; files: FileChange[]; error?: string };
export type ReviewComment = { id: string; repo_id: string; path: string | null; side: 'old' | 'new' | ''; line: number | null; code: string | null; body: string; author: string; state: 'note' | 'draft' | 'sent'; severity?: 'must_fix' | 'consider' | null };
type Requirement = { text: string; status: 'met' | 'partly' | 'not_met' | 'unverified'; where?: string; how?: string; missing?: boolean };
type Proof = {
  report: { requirements: Requirement[]; screenshots: { file: string; caption: string }[]; at: number } | null;
  check: { by: string; account: string; same: boolean; verdict: 'good' | 'needs_work'; summary: string; requirements: Requirement[]; must_fix: number; findings: number; fixed: boolean; at: number } | null;
  checks: { command: string; result: 'passed' | 'failed' | 'unclear'; output: string; at: number }[];
};
type View = {
  pipeline_id: string; issue_key: string; title: string | null; url: string | null; branch: string | null; thread_id: string | null; repos: RepoChange[]; comments: ReviewComment[];
  job: { id: string; status: string; note: string | null; type: string } | null; waiting: { id: string; error: string | null } | null; summary: string | null; review_first: boolean; proof: Proof;
};
type Line = { kind: 'hunk' | 'ctx' | 'add' | 'del' | 'note'; old?: number; new?: number; text: string };

export const reviewPath = (pipelineId: string, issueKey: string) => `${encodeURIComponent(pipelineId)}/${encodeURIComponent(issueKey)}`;

/** A unified diff of one file as lines with their numbers in the old and new file. */
export function parsePatch(patch: string): Line[] {
  const out: Line[] = [];
  let o = 0, n = 0, inside = false;
  const rows = patch.split('\n');
  if (rows[rows.length - 1] === '') rows.pop();
  for (const r of rows) {
    const h = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@(.*)$/.exec(r);
    if (h) { o = +h[1]; n = +h[2]; inside = true; out.push({ kind: 'hunk', text: h[3].trim() }); continue; }
    if (!inside) continue;
    const text = r.slice(1).replace(/\r$/, '');
    if (r[0] === '+') out.push({ kind: 'add', new: n++, text });
    else if (r[0] === '-') out.push({ kind: 'del', old: o++, text });
    else if (r[0] === '\\') out.push({ kind: 'note', text: r.slice(2) });
    else out.push({ kind: 'ctx', old: o++, new: n++, text });
  }
  return out;
}

const STATUS: Record<string, [string, string]> = { added: ['Added', 'ok'], modified: ['Changed', ''], deleted: ['Deleted', 'err'], renamed: ['Renamed', 'accent'] };

function CommentBox({ onSave, onCancel }: { onSave: (text: string) => Promise<unknown>; onCancel: () => void }) {
  const [text, setText] = useState('');
  const [busy, setBusy] = useState(false);
  const save = async () => { if (!text.trim() || busy) return; setBusy(true); await onSave(text); setBusy(false); };
  return (
    <div className="rv-box">
      <textarea autoFocus rows={3} aria-label="Comment" placeholder="What should change here? (Ctrl Enter to add)" value={text} onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => { if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) { e.preventDefault(); void save(); } if (e.key === 'Escape') { e.stopPropagation(); if (!text.trim()) onCancel(); } }} />
      <div className="row"><button className="btn sm primary" disabled={!text.trim() || busy} onClick={save}>Add Comment</button><button className="btn sm ghost" onClick={onCancel}>Cancel</button></div>
    </div>
  );
}

function CommentCard({ c }: { c: ReviewComment }) {
  return (
    <div className="rv-comment">
      <div className="row small"><b>{c.author === 'you' ? 'You' : c.author}</b>{c.severity && <span className={`pill ${c.severity === 'must_fix' ? 'err' : ''}`}>{c.severity === 'must_fix' ? 'Must Fix' : 'Consider'}</span>}{c.state !== 'note' && <span className={`pill ${c.state === 'draft' ? 'warn' : ''}`}>{c.state === 'draft' ? 'Not Sent' : 'Sent'}</span>}<span className="grow" />
        {c.author !== 'you' && c.state !== 'sent' && <button className="btn ghost sm" onClick={() => act(() => post(`/review-comments/${c.id}/choose`, { on: c.state === 'note' }))}>{c.state === 'note' ? 'Add to My Comments' : 'Leave Out'}</button>}
        {c.author === 'you' && c.state === 'draft' && <button className="btn ghost icon sm" aria-label="Delete Comment" title="Delete Comment" onClick={() => act(() => del(`/review-comments/${c.id}`))}><Icon name="trash" size={12} /></button>}</div>
      <Markdown className="pr-body" text={c.body} />
    </div>
  );
}

const REQ: Record<Requirement['status'], [string, string]> = { met: ['Met', 'ok'], partly: ['Partly', 'warn'], not_met: ['Not Met', 'err'], unverified: ['Not Checked', ''] };
const CHECK: Record<Proof['checks'][number]['result'], [string, string]> = { passed: ['Passed', 'ok'], failed: ['Failed', 'err'], unclear: ['Result Hidden', 'warn'] };

function Shot({ base, s }: { base: string; s: { file: string; caption: string } }) {
  const img = useApi<{ src: string }>(`${base}/screenshots/${s.file}`);
  const [big, setBig] = useState(false);
  if (!img.data) return img.error ? <span className="small muted">Screenshot missing</span> : <span className="spinner" />;
  return (
    <>
      <button className="rv-shot" title={s.caption || 'Open Screenshot'} onClick={() => setBig(true)}><img src={img.data.src} alt={s.caption || 'Screenshot'} /><span className="small muted ellipsis">{s.caption}</span></button>
      {big && <Modal title={s.caption || 'Screenshot'} onClose={() => setBig(false)}><img src={img.data.src} alt={s.caption || 'Screenshot'} style={{ maxWidth: '100%' }} /></Modal>}
    </>
  );
}

/** How the work is known to be right: requirements, the checks that really ran, screenshots and the second opinion. */
function ProofCard({ base, p }: { base: string; p: Proof }) {
  const { report, check, checks } = p;
  if (!report && !check && !checks.length) return null;
  const list = (rows: Requirement[]) => rows.map((r, i) => (
    <div key={i} className="rv-req">
      <span className={`pill ${REQ[r.status][1]}`}>{REQ[r.status][0]}</span>
      <div className="col grow" style={{ gap: 0, minWidth: 0 }}><span>{r.text}</span>
        {(r.where || r.how) && <span className="small muted">{r.where && <span className="mono">{r.where}</span>}{r.missing && <span style={{ color: 'var(--err)' }}> (no such file)</span>}{r.where && r.how ? ' · ' : ''}{r.how}</span>}</div>
    </div>
  ));
  return (
    <div className="card">
      <div className="card-head"><h2>Is It Right?</h2></div>
      <div className="card-body col" style={{ gap: 14 }}>
        {report && <div><div className="small muted">Requirements, as the agent reports them</div>{list(report.requirements)}</div>}
        {checks.length > 0 && <div><div className="small muted">Checks that ran</div>{checks.map((c, i) => (
          <details key={i} className="rv-check"><summary><span className={`pill ${CHECK[c.result][1]}`} title={c.result === 'unclear' ? 'The command hides whether the check passed. Read its output.' : undefined}>{CHECK[c.result][0]}</span><span className="mono small ellipsis">{c.command}</span></summary><pre>{c.output || 'No output'}</pre></details>
        ))}</div>}
        {report && !checks.length && <div className="warn-box">No tests, type checks or builds were run for this change.</div>}
        {!!report?.screenshots.length && <div className="rv-shots">{report.screenshots.map((s) => <Shot key={s.file} base={base} s={s} />)}</div>}
        {check && <div><div className="row small muted">Second opinion by {check.by} ({check.account}){check.same ? ', the account that did the work' : ''}</div>
          <div className="rv-req"><span className={`pill ${check.verdict === 'good' ? 'ok' : 'warn'}`}>{check.verdict === 'good' ? 'Looks Right' : 'Found Problems'}</span>
            <span className="grow">{check.summary}{check.must_fix > 0 && <span className="muted"> {check.fixed ? `The agent then worked on the ${check.must_fix} that had to be fixed. The fixes weren't checked again.` : `${check.must_fix} must be fixed.`}</span>}</span></div>
          {check.requirements.length > 0 && <details className="rv-check"><summary><span className="small">Its view of each requirement</span></summary>{list(check.requirements)}</details>}</div>}
      </div>
    </div>
  );
}

function FileCard({ base, repo, file, comments, viewed, setViewed, startOpen }: {
  base: string; repo: RepoChange; file: FileChange; comments: ReviewComment[]; viewed: boolean; setViewed: (v: boolean) => void; startOpen: boolean;
}) {
  const [open, setOpen] = useState(startOpen && !viewed);
  const [near, setNear] = useState(false);
  const [patch, setPatch] = useState<{ lines: Line[]; tooLarge?: boolean } | null>(null);
  const [error, setError] = useState('');
  const [at, setAt] = useState<string | null>(null); // the line (side:number) or 'file' being commented on
  const box = useRef<HTMLDivElement>(null);
  // Load a diff only once it is about to be seen.
  useEffect(() => {
    const io = new IntersectionObserver((e) => { if (e.some((x) => x.isIntersecting)) setNear(true); }, { rootMargin: '600px' });
    if (box.current) io.observe(box.current);
    return () => io.disconnect();
  }, []);
  useEffect(() => {
    if (!open || !near || file.binary) return;
    let on = true;
    setError('');
    api<{ patch: string; tooLarge?: boolean }>(`${base}/patch`, { body: { repo_id: repo.repo_id, from: repo.from, tree: repo.tree, path: file.path, old_path: file.old_path } })
      .then((p) => on && setPatch({ lines: parsePatch(p.patch), tooLarge: p.tooLarge })).catch((e) => on && setError(e.message));
    return () => { on = false; };
  }, [open, near, file.blob, repo.from]);
  const add = (side: string, line: number | null, code: string | null) => async (body: string) => {
    if (await act(() => post(`${base}/comments`, { repo_id: repo.repo_id, path: file.path, side, line, code, body }))) setAt(null);
  };
  const shown = new Set<string>();
  const [label, cls] = STATUS[file.status];
  const rows = (patch?.lines ?? []).map((l, i) => {
    if (l.kind === 'hunk') return <tr key={i} className="rv-hunk"><td colSpan={3}>{l.text || '…'}</td></tr>;
    if (l.kind === 'note') return <tr key={i} className="rv-hunk"><td colSpan={3}>{l.text}</td></tr>;
    const side = l.kind === 'del' ? 'old' : 'new';
    const no = side === 'old' ? l.old! : l.new!;
    const id = `${side}:${no}`;
    const here = comments.filter((c) => c.line === no && c.side === side);
    here.forEach((c) => shown.add(c.id));
    return [
      <tr key={i} className={`rv-line ${l.kind}`}>
        <td className="rv-no">{l.old ?? ''}</td>
        <td className="rv-no">{l.new ?? ''}<button className="rv-add" aria-label={`Comment on line ${no}`} title="Comment On This Line" onClick={() => setAt(id)}><Icon name="plus" size={11} /></button></td>
        <td className="rv-code"><span aria-hidden="true" className="rv-sign">{l.kind === 'add' ? '+' : l.kind === 'del' ? '−' : ' '}</span>{l.text}</td>
      </tr>,
      (here.length > 0 || at === id) && (
        <tr key={`${i}c`}><td colSpan={3} className="rv-talk">
          {here.map((c) => <CommentCard key={c.id} c={c} />)}
          {at === id && <CommentBox onSave={add(side, no, l.text)} onCancel={() => setAt(null)} />}
        </td></tr>
      ),
    ];
  });
  // Comments on the file, and ones whose line isn't in the diff any more.
  const loose = comments.filter((c) => !shown.has(c.id));
  return (
    <div className="card rv-file" ref={box} id={`rv-${repo.repo_id}-${file.path}`}>
      <div className="card-head rv-head">
        <button className="btn ghost icon sm" aria-expanded={open} aria-label={`${open ? 'Hide' : 'Show'} ${file.path}`} onClick={() => setOpen(!open)}><Icon name={open ? 'down' : 'right'} size={13} /></button>
        <span className="mono ellipsis grow" title={file.path}>{file.old_path && <span className="muted">{file.old_path} → </span>}{file.path}</span>
        {file.status !== 'modified' && <span className={`pill ${cls}`}>{label}</span>}
        <span className="mono small rv-plus">+{file.additions}</span><span className="mono small rv-minus">−{file.deletions}</span>
        <button className="btn sm ghost" onClick={() => { setOpen(true); setAt('file'); }}>Comment</button>
        <label className="check small"><input type="checkbox" checked={viewed} onChange={(e) => { setViewed(e.target.checked); setOpen(!e.target.checked); }} />Viewed</label>
      </div>
      {open && (
        <>
          {(at === 'file' || loose.length > 0) && <div className="rv-talk">
            {loose.map((c) => <div key={c.id}>{c.line != null && <div className="small muted mono">Line {c.line}{c.code ? `: ${c.code}` : ''}</div>}<CommentCard c={c} /></div>)}
            {at === 'file' && <CommentBox onSave={add('', null, null)} onCancel={() => setAt(null)} />}
          </div>}
          {file.binary ? <div className="empty small rv-pad">This file isn't text, so there is no diff to show.</div>
            : error ? <div className="error-box" style={{ margin: 12 }}>{error}</div>
            : !patch ? <div className="empty small rv-pad"><span className="spinner" /></div>
            : patch.tooLarge ? <div className="empty small rv-pad">This diff is too large to show. Open the file in {repo.worktree}.</div>
            : !patch.lines.length ? <div className="empty small rv-pad">{file.status === 'renamed' ? 'Renamed without changes.' : 'The file is empty.'}</div>
            : <div className="rv-scroll"><table className="rv-table"><tbody>{rows}</tbody></table></div>}
        </>
      )}
    </div>
  );
}

export default function Review({ arg }: { arg?: string }) {
  const [pid, issue] = (arg ?? '').split('/').map(decodeURIComponent);
  const base = pid && issue ? `/tickets/${reviewPath(pid, issue)}` : null;
  const v = useApi<View>(base ? `${base}/changes` : null, ['reviews', 'jobs', 'prs']);
  const [sending, setSending] = useState(false);
  const [general, setGeneral] = useState(false);
  const store = `review-viewed:${pid}/${issue}`;
  const [seen, setSeen] = useState<Record<string, string>>({});
  useEffect(() => { try { setSeen(JSON.parse(localStorage.getItem(store) ?? '{}')); } catch { setSeen({}); } }, [store]);
  const d = v.data;
  const all = useMemo(() => (d?.repos ?? []).flatMap((r) => r.files.map((f) => ({ r, f, k: `${r.repo_id}:${f.path}` }))), [d]);
  // "Viewed" lasts as long as the file stays the same.
  const isSeen = (x: { f: FileChange; k: string }) => seen[x.k] === (x.f.blob || x.f.status);
  const mark = (x: { f: FileChange; k: string }, on: boolean) => setSeen((s) => {
    const next = { ...s };
    if (on) next[x.k] = x.f.blob || x.f.status; else delete next[x.k];
    localStorage.setItem(store, JSON.stringify(next));
    return next;
  });

  if (!base) return <div className="empty">Open a ticket's changes from the Planner or its thread.</div>;
  if (!d) return <div className="empty">{v.error ? v.error : <span className="spinner" />}</div>;
  const drafts = d.comments.filter((c) => c.state === 'draft');
  const add = all.reduce((n, x) => n + x.f.additions, 0), rem = all.reduce((n, x) => n + x.f.deletions, 0);
  const viewed = all.filter(isSeen).length;
  const overall = d.comments.filter((c) => !c.path);
  const running = d.job?.status === 'running';
  const broken = d.repos.some((r) => r.error);

  const send = async () => {
    setSending(true);
    if (await act(() => post(`${base}/feedback`))) toast(`Sent ${drafts.length} comment${drafts.length === 1 ? '' : 's'}. The agent works on ${drafts.length === 1 ? 'it' : 'them'} next.`);
    setSending(false);
  };
  const approve = async () => {
    setSending(true);
    if (await act(() => post(`${base}/approve`, { trees: Object.fromEntries(d.repos.map((r) => [r.repo_id, r.tree])) }))) { toast(`${issue} approved. It is pushed next.`); }
    await v.reload();
    setSending(false);
  };

  return (
    <div className="page">
      <div className="page-head">
        <button className="btn ghost icon" aria-label="Back" title="Back" onClick={() => history.back()}><span style={{ transform: 'rotate(180deg)', display: 'flex' }}><Icon name="right" size={15} /></span></button>
        <h1>{issue}</h1>
        <span className="sub ellipsis grow">{(d.title ?? '').replace(`${issue}: `, '')}</span>
        {d.url && <a className="btn ghost icon" href={d.url} target="_blank" rel="noreferrer" title="Open Ticket" aria-label="Open Ticket"><Icon name="external" size={14} /></a>}
        {d.thread_id && <button className="btn" onClick={() => navigate('chat', d.thread_id!)}><Icon name="chat" size={14} />Thread</button>}
        <button className={`btn ${drafts.length ? 'primary' : ''}`} disabled={!drafts.length || sending} onClick={send}><Icon name="send" size={14} />Send Comments{drafts.length ? ` (${drafts.length})` : ''}</button>
        {d.waiting && <button className={`btn ${drafts.length ? '' : 'primary'}`} disabled={!!drafts.length || sending || running || broken} onClick={approve}
          title={drafts.length ? 'Send or delete your comments first' : 'Push these changes and open the pull requests'}><Icon name="check" size={14} />Approve and Push</button>}
      </div>
      <div className="rv">
        <aside className="rv-side">
          <div className="small muted">{all.length} File{all.length === 1 ? '' : 's'} · <span className="mono rv-plus">+{add}</span> <span className="mono rv-minus">−{rem}</span> · {viewed} Viewed</div>
          {d.repos.filter((r) => r.files.length || r.error).map((r) => (
            <div key={r.repo_id} className="col" style={{ gap: 2 }}>
              <div className="rv-repo"><b className="ellipsis grow">{r.label}</b>{r.pr_url && <a className="small" href={r.pr_url} target="_blank" rel="noreferrer">PR</a>}</div>
              {r.files.map((f) => {
                const x = { f, k: `${r.repo_id}:${f.path}` };
                const n = d.comments.filter((c) => c.repo_id === r.repo_id && c.path === f.path).length;
                const cut = f.path.lastIndexOf('/');
                return (
                  <button key={f.path} className={`rv-item${isSeen(x) ? ' seen' : ''}`} title={f.path} onClick={() => document.getElementById(`rv-${r.repo_id}-${f.path}`)?.scrollIntoView({ block: 'start' })}>
                    <span className={`rv-dot ${f.status}`} aria-label={STATUS[f.status][0]} />
                    <span className="col grow" style={{ gap: 0, minWidth: 0 }}><span className="ellipsis">{f.path.slice(cut + 1)}</span>{cut > 0 && <span className="small muted ellipsis">{f.path.slice(0, cut)}</span>}</span>
                    {n > 0 && <span className="pill warn">{n}</span>}{isSeen(x) && <Icon name="check" size={12} />}
                  </button>
                );
              })}
            </div>
          ))}
        </aside>
        <div className="rv-main">
          {d.waiting && !running && <div className="warn-box">{d.waiting.error ?? 'These changes are waiting for you. Nothing is pushed until you approve them.'}</div>}
          {running && <div className="warn-box row"><span className="spinner" />{d.job?.note ?? 'The agent is working on this ticket, so these files can still change.'}</div>}
          {d.job && !running && <div className="warn-box">{d.job.type === 'review_feedback' ? 'Your comments are queued for the agent.' : 'A job for this ticket is waiting in the Planner.'}</div>}
          {d.summary && <div className="card card-body"><div className="small muted" style={{ marginBottom: 4 }}>What the agent says it did</div><Markdown text={d.summary} /></div>}
          <ProofCard base={base} p={d.proof} />
          {(overall.length > 0 || general) && <div className="card card-body col">
            {overall.map((c) => <CommentCard key={c.id} c={c} />)}
            {general && <CommentBox onCancel={() => setGeneral(false)} onSave={async (body) => { if (await act(() => post(`${base}/comments`, { repo_id: d.repos[0]?.repo_id ?? '', path: null, side: '', line: null, body }))) setGeneral(false); }} />}
          </div>}
          {!general && all.length > 0 && <button className="btn sm ghost" style={{ alignSelf: 'flex-start' }} onClick={() => setGeneral(true)}><Icon name="plus" size={12} />Comment on the Whole Change</button>}
          {d.repos.map((r) => (r.files.length > 0 || r.error) && (
            <section key={r.repo_id} className="col" style={{ gap: 10 }}>
              <div className="row"><h2 className="rv-title">{r.label}</h2><span className="small muted">compared with <span className="mono">{r.base}</span></span></div>
              {r.error && <div className="error-box">{r.error}</div>}
              {r.files.map((f) => { const x = { f, k: `${r.repo_id}:${f.path}` }; return (
                <FileCard key={f.path} base={base} repo={r} file={f} comments={d.comments.filter((c) => c.repo_id === r.repo_id && c.path === f.path)} viewed={isSeen(x)} setViewed={(on) => mark(x, on)}
                  startOpen={all.length <= 40 && f.additions + f.deletions <= 800 && f.status !== 'deleted'} />
              ); })}
            </section>
          ))}
          {!all.length && !broken && <div className="empty">This ticket has no changes compared with its base branch{d.repos.some((r) => r.pr_state === 'merged') ? ': its work is merged' : ''}.</div>}
        </div>
      </div>
    </div>
  );
}
