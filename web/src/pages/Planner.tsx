import { useEffect, useMemo, useState } from 'react';
import { api, post, useApi, useEvents, timeAgo, type Job, type Pipeline, type PullRequest } from '../api';
import { Icon, act } from '../components/ui';
import { navigate } from '../App';
import { useTable, TableBar, Pager, NoMatches, optionsOf, type FilterDef } from '../components/table';
import { BaseBranchPicker, ResolveConflicts } from '../components/branches';
import { reviewPath } from './Review';
import { stepText } from './Chat';

const PRIORITIES = ['Highest', 'High', 'Medium', 'Low', 'Lowest'];

const TYPE_LABEL: Record<string, string> = { jira_issue: 'Jira Ticket', jira_comment: 'Jira Comments', confluence_task: 'Confluence Task', pr_comment: 'PR Comments', comments: 'Jira and PR Comments', merge_update: 'Update and Resolve Conflicts', review_feedback: 'Your Review Comments', build_failed: 'Failed Build', thread_push: 'Changes From the Thread' };
const STATUS_LABEL: Record<string, string> = { running: 'Running', review: 'Needs Your Review', queued: 'Queued', pending_approval: 'Needs Approval', done: 'Done', failed: 'Failed', skipped: 'Skipped', cancelled: 'Cancelled' };
const PRIORITY_CLASS: Record<number, string> = { 1: 'err', 2: 'warn', 3: '', 4: '', 5: '' };
const STATUS_CLASS: Record<string, string> = { running: 'accent', review: 'warn', queued: '', pending_approval: 'warn', done: 'ok', failed: 'err', skipped: '', cancelled: '' };

/** A ticket being worked on, with the last thing its agent did. */
function Tile({ job, step }: { job: Job; step?: Job['step'] }) {
  const m = /^([A-Z][A-Z0-9]+-\d+):?\s*(.+)$/.exec(job.title);
  const now = job.note || (step ? stepText(step.name, step.input) : '') || 'Working…';
  return (
    <div className="tile">
      <div className="row"><span className="key">{job.issue_key ?? m?.[1]}</span>{job.priority && <span className={`pill ${PRIORITY_CLASS[job.priority_rank ?? 3] ?? ''}`} title="Jira priority">{job.priority}</span>}<span className="grow" /><span className="small muted">{timeAgo(job.started_at ?? job.created_at)}</span></div>
      <div className="name">{m?.[2] ?? job.title}</div>
      <div className="now small muted" title={now}><span className="spinner" /><span className={job.note ? '' : 'ellipsis'}>{now}</span></div>
      {job.overlaps?.map((o) => <div key={o.key} className="small same" title={o.files.join('\n')}>{o.key} is also changing {o.files[0].split('/').pop()}{o.files.length > 1 && ` and ${o.files.length - 1} more`}</div>)}
      <div className="row">
        {job.thread_id && <button className="btn sm ghost" style={{ marginLeft: -8 }} onClick={() => navigate('chat', job.thread_id!)}><Icon name="chat" size={13} />Thread</button>}
        {job.branch && job.pipeline_id && job.issue_key && <button className="btn sm ghost" title="See what this ticket changes" onClick={() => navigate('review', reviewPath(job.pipeline_id!, job.issue_key!))}><Icon name="doc" size={13} />Changes</button>}
        <span className="grow" />
        <button className="btn sm" onClick={() => act(() => post(`/jobs/${job.id}/cancel`))}><Icon name="stop" size={12} />Stop</button>
      </div>
    </div>
  );
}

function JobRow({ job, idx, rules, drag, waitsFor, approved }: { job: Job; idx?: number; rules: Map<string, Pipeline>; drag?: any; waitsFor?: string; approved?: Set<string> }) {
  const rule = job.pipeline_id ? rules.get(job.pipeline_id) : undefined;
  const a = (action: string) => act(() => post(`/jobs/${job.id}/${action}`));
  const blocked = !!job.blocked_by?.length;
  return (
    <div className={`job ${drag?.className ?? ''}`} draggable={!!drag} onDragStart={drag?.onDragStart} onDragOver={drag?.onDragOver} onDrop={drag?.onDrop} onDragEnd={drag?.onDragEnd} tabIndex={drag ? 0 : undefined} aria-label={drag ? `${job.title}, number ${(idx ?? 0) + 1}. Alt Up or Alt Down moves it.` : undefined}
      onKeyDown={drag && ((e) => { if (e.altKey && e.target === e.currentTarget && (e.key === 'ArrowUp' || e.key === 'ArrowDown')) { e.preventDefault(); drag.onMove(e.key === 'ArrowUp' ? -1 : 1); } })}>
      {drag ? <span className="handle" title="Drag to reprioritize"><Icon name="grip" size={14} /></span> : null}
      {idx !== undefined && <span className="pos">{idx + 1}</span>}
      <div className="col grow" style={{ gap: 2, minWidth: 0 }}>
        <div className="row" style={{ minWidth: 0 }}>
          {job.status === 'running' && <span className="spinner" />}
          <span className="ellipsis" style={{ fontWeight: 500 }}>{job.title}</span>
        </div>
        <div className="row small muted wrap">
          {job.priority && <span className={`pill ${PRIORITY_CLASS[job.priority_rank ?? 3] ?? ''}`} title="Jira priority">{job.priority}</span>}
          <span className="pill">{TYPE_LABEL[job.type] ?? job.type}</span>
          <span>{rule?.label ?? 'Deleted Project'}</span>
          {job.branch && <span className="mono">{job.branch}</span>}
          {!job.branch && rule?.repo_id && ['queued', 'pending_approval'].includes(job.status) && ['jira_issue', 'confluence_task'].includes(job.type) &&
            <BaseBranchPicker jobId={job.id} repoId={rule.repo_id} value={job.base_branch} />}
          {job.branch && job.base_branch && <span className="muted">from <span className="mono">{job.base_branch}</span></span>}
          <span>{timeAgo(job.finished_at ?? job.started_at ?? job.created_at)}</span>
        </div>
        {waitsFor ? <div className="small muted">Starts when the running work on {waitsFor} is done</div>
          : blocked && <div className="small" style={{ color: 'var(--warn)' }} title={job.blocked_by!.map((t) => `${t.key}: ${t.summary}`).join('\n')}>Waiting for {job.blocked_by!.map((t) => t.key).join(', ')} to finish</div>}
        {job.status === 'running' && job.note && <div className="small muted">{job.note}</div>}
        {job.error && <div className="small" style={{ color: job.status === 'failed' ? 'var(--err)' : 'var(--warn)' }}>{job.error}</div>}
      </div>
      <span className={`pill ${STATUS_CLASS[job.status] ?? ''}`}>{STATUS_LABEL[job.status] ?? job.status}</span>
      {job.url && <a className="btn ghost icon" href={job.url} target="_blank" rel="noreferrer" title="Open source"><Icon name="external" size={14} /></a>}
      {job.pr_url && <a className="btn sm" href={job.pr_url} target="_blank" rel="noreferrer"><Icon name="git" size={13} />PR</a>}
      {job.branch && job.pipeline_id && job.issue_key && <button className={`btn sm ${job.status === 'review' ? 'primary' : 'ghost'}`} title="See what this ticket changes" onClick={() => navigate('review', reviewPath(job.pipeline_id!, job.issue_key!))}><Icon name="doc" size={13} />{job.status === 'review' ? 'Review' : 'Changes'}</button>}
      {job.thread_id && <button className="btn sm ghost" onClick={() => navigate('chat', job.thread_id!)}><Icon name="chat" size={13} />Thread</button>}
      {job.pr_url && job.pipeline_id && job.issue_key && !['running', 'review'].includes(job.status) && <ResolveConflicts pipelineId={job.pipeline_id} issueKey={job.issue_key} approved={!!approved?.has(`${job.pipeline_id}:${job.issue_key}`)} />}
      {job.status === 'pending_approval' && <button className="btn sm primary" onClick={() => a('approve')}><Icon name="check" size={13} />Approve</button>}
      {['queued', 'pending_approval'].includes(job.status) && !waitsFor && !job.start_now && <button className="btn sm ghost" title="Start it now, beside what is running" onClick={() => a('start')}><Icon name="play" size={12} />{blocked ? 'Start Anyway' : 'Start Now'}</button>}
      {['queued', 'pending_approval'].includes(job.status) && <button className="btn sm ghost" title="Run next" onClick={() => a('top')}><Icon name="up" size={13} /></button>}
      {['queued', 'pending_approval'].includes(job.status) && <button className="btn sm ghost" onClick={() => a('skip')}>Skip</button>}
      {job.status === 'review' && <button className="btn sm ghost" title="Close this without pushing. The work stays on its branch." onClick={() => a('skip')}>Don't Push</button>}
      {job.status === 'running' && <button className="btn sm" onClick={() => a('cancel')}><Icon name="stop" size={12} />Stop</button>}
      {['failed', 'cancelled', 'skipped'].includes(job.status) && <button className="btn sm" onClick={() => a('retry')}><Icon name="refresh" size={13} />Retry</button>}
    </div>
  );
}

export default function Planner() {
  const jobs = useApi<{ active: Job[]; recent: Job[]; paused: boolean; at_once: number; most: number }>('/jobs', ['jobs']);
  const rules = useApi<Pipeline[]>('/pipelines', ['graph']);
  const ruleMap = useMemo(() => new Map((rules.data ?? []).map((r) => [r.id, r])), [rules.data]);
  const prs = useApi<PullRequest[]>('/prs', ['prs']);
  const approved = useMemo(() => new Set((prs.data ?? []).filter((p) => p.approved && p.state === 'open').map((p) => `${p.pipeline_id}:${p.issue_key}`)), [prs.data]);
  const [dragId, setDragId] = useState<string | null>(null);
  const [overId, setOverId] = useState<string | null>(null);
  const [polling, setPolling] = useState(false);

  const active = jobs.data?.active ?? [];
  const running = active.filter((j) => j.status === 'running');
  const review = active.filter((j) => j.status === 'review');
  const waiting = active.filter((j) => j.status !== 'running' && j.status !== 'review');
  const busy = new Set(running.map((j) => `${j.pipeline_id}:${j.issue_key}`));
  const atOnce = jobs.data?.at_once ?? 1;
  const setAtOnce = (n: number) => act(async () => { await post('/jobs/at-once', { n }); await jobs.reload(); });
  // The agents' latest steps, as they happen.
  const [steps, setSteps] = useState<Record<string, Job['step']>>({});
  useEvents((e) => { if (e.type === 'message' && e.message?.kind === 'tool_use') setSteps((x) => ({ ...x, [e.threadId]: e.message.content })); });

  // Dropping a waiting job on Now Running starts it beside the others.
  const full = running.length >= (jobs.data?.most ?? 5);
  const startNow = !dragId ? {} : {
    onDragOver: (e: React.DragEvent) => { if (!full) { e.preventDefault(); setOverId('running'); } },
    onDragLeave: (e: React.DragEvent) => { if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setOverId(null); },
    onDrop: (e: React.DragEvent) => { e.preventDefault(); const id = dragId; setDragId(null); setOverId(null); void act(() => post(`/jobs/${id}/start`)); },
  };

  // Filters shared by Up Next (local) and History (server).
  const ruleOpts = (rules.data ?? []).map((r) => ({ value: r.id, label: r.label }));
  const typeOpts = Object.entries(TYPE_LABEL).map(([value, label]) => ({ value, label }));
  const prioOpts = [...new Set([...PRIORITIES, ...optionsOf(active, (j) => j.priority).map((o) => o.value)])].map((p) => ({ value: p, label: p }));
  const upFilters: FilterDef<Job>[] = [
    { key: 'pipeline', label: 'Projects', options: ruleOpts, match: (j, v) => j.pipeline_id === v },
    { key: 'type', label: 'Types', options: typeOpts, match: (j, v) => j.type === v },
    { key: 'priority', label: 'Priorities', options: prioOpts, match: (j, v) => (j.priority ?? 'Medium') === v },
    { key: 'status', label: 'States', options: [{ value: 'queued', label: 'Queued' }, { value: 'pending_approval', label: 'Needs Approval' }], match: (j, v) => j.status === v },
  ];
  const up = useTable(waiting, { text: (j) => `${j.title} ${j.issue_key ?? ''} ${j.priority ?? ''} ${ruleMap.get(j.pipeline_id ?? '')?.label ?? ''} ${TYPE_LABEL[j.type] ?? ''}`, filters: upFilters, pageSize: 25 });

  // Drag works on the whole queue, so moving a job inside a filtered or later page keeps everything else in place.
  const drop = async (targetId: string) => {
    if (!dragId || dragId === targetId) return;
    const all = waiting.map((j) => j.id);
    const to = all.indexOf(targetId);
    if (to < 0 || !all.includes(dragId)) return; // it started or finished while being dragged
    // Takes the target's place: above it when moving up, below it when moving down.
    const ids = all.filter((id) => id !== dragId);
    ids.splice(to, 0, dragId);
    jobs.setData({ ...jobs.data!, active: [...running, ...review, ...ids.map((id) => waiting.find((j) => j.id === id)!)] });
    await act(() => post('/jobs/reorder', { ids }));
  };

  // History pages come from the server.
  const [hq, setHq] = useState('');
  const [hv, setHv] = useState<Record<string, string>>({});
  const [hpage, setHpage] = useState(0);
  const [hist, setHist] = useState<{ items: Job[]; total: number } | null>(null);
  const [hloading, setHloading] = useState(false);
  const HSIZE = 20;
  const loadHistory = async () => {
    setHloading(true);
    try { setHist(await api('/jobs/history', { method: 'POST', body: { q: hq, page: hpage, size: HSIZE, ...hv } })); } catch { /* keep the last page */ }
    setHloading(false);
  };
  useEffect(() => { const t = setTimeout(loadHistory, hq ? 250 : 0); return () => clearTimeout(t); }, [hq, hpage, JSON.stringify(hv)]);
  useEffect(() => setHpage(0), [hq, JSON.stringify(hv)]);
  useEvents((e) => { if (e.type === 'invalidate' && e.topic === 'jobs') void loadHistory(); });
  const histFilters = [
    { key: 'status', label: 'Results', options: ['done', 'failed', 'cancelled', 'skipped'].map((v) => ({ value: v, label: STATUS_LABEL[v] })) },
    { key: 'pipeline', label: 'Projects', options: ruleOpts },
    { key: 'type', label: 'Types', options: typeOpts },
    { key: 'priority', label: 'Priorities', options: PRIORITIES.map((p) => ({ value: p, label: p })) },
  ];
  const histActive = !!hq || Object.values(hv).some(Boolean);

  return (
    <div className="page">
      <div className="page-head">
        <h1>Planner</h1>
        
        <span className="grow" />
        <button className="btn" disabled={polling} onClick={async () => { setPolling(true); await act(() => post('/poll'), 'Checked Jira, Confluence and PRs'); setPolling(false); }}>
          {polling ? <span className="spinner" /> : <Icon name="refresh" size={14} />}Check Now
        </button>
        <button className="btn" title="Re-sort everything waiting by Jira priority, oldest first within a priority. Undoes manual moves." onClick={() => act(() => post('/jobs/sort'), 'Sorted by Jira priority')}>
          <Icon name="up" size={14} />Sort by Jira Priority
        </button>
        <button className={`btn ${jobs.data?.paused ? 'primary' : ''}`} onClick={() => act(() => post('/jobs/pause', { paused: !jobs.data?.paused }))}>
          <Icon name={jobs.data?.paused ? 'play' : 'pause'} size={14} />{jobs.data?.paused ? 'Resume Planner' : 'Pause Planner'}
        </button>
      </div>
      <div className="page-body col" style={{ gap: 18 }}>
        {jobs.data?.paused && <div className="warn-box">The planner is paused. New work is still collected, but nothing starts by itself until you resume.</div>}
        <div className="card start-here" {...startNow}>
          {dragId && <div className={`start-drop${overId === 'running' ? ' over' : ''}`}>{full ? `${running.length} Tickets Are Running Already` : 'Drop to Start Now'}</div>}
          <div className="card-head"><h2>Now Running</h2>{running.length > 0 && <span className="muted small">{running.length} Ticket{running.length === 1 ? '' : 's'}</span>}
            <span className="grow" />
            <span title="How many tickets start by themselves at the same time. You can drag more up from Up Next. More needs more memory and reaches your usage limit sooner.">At Once</span>
            <span className="stepper">
              <button className="btn ghost icon" aria-label="One Less at Once" title="One Less" disabled={atOnce <= 1} onClick={() => setAtOnce(atOnce - 1)}><Icon name="down" size={14} /></button>
              <b aria-live="polite">{atOnce}</b>
              <button className="btn ghost icon" aria-label="One More at Once" title="One More" disabled={atOnce >= 5} onClick={() => setAtOnce(atOnce + 1)}><Icon name="up" size={14} /></button>
            </span>
          </div>
          {running.length ? <div className="tiles">{running.map((j) => <Tile key={j.id} job={j} step={(j.thread_id ? steps[j.thread_id] : null) ?? j.step} />)}</div> : <div className="empty small" style={{ padding: 16 }}>Nothing running</div>}
        </div>
        {review.length > 0 && <div className="card">
          <div className="card-head"><h2>Needs Your Review</h2><span className="muted small">Pushed only once you approve</span></div>
          {review.map((j) => <JobRow key={j.id} job={j} rules={ruleMap} />)}
        </div>}
        <div className="card">
          <div className="card-head"><h2>Up Next</h2><span className="muted small">{up.active ? `${up.filtered.length} of ${waiting.length}` : waiting.length} Waiting</span></div>
          {<TableBar q={up.q} total={up.all.length} setQ={up.setQ} placeholder="Search Ticket, Title or Project" filters={up.filters} values={up.values} setValue={up.setValue} active={up.active} clear={up.clear} />}
          {up.rows.map((j) => (
            <JobRow key={j.id} job={j} idx={waiting.indexOf(j)} rules={ruleMap} waitsFor={busy.has(`${j.pipeline_id}:${j.issue_key}`) ? j.issue_key ?? undefined : undefined} drag={{
              className: `${dragId === j.id ? 'dragging' : ''} ${dragId && overId === j.id && dragId !== j.id ? (waiting.findIndex((x) => x.id === dragId) < waiting.indexOf(j) ? 'drop-target below' : 'drop-target') : ''}`,
              onDragStart: (e: React.DragEvent) => { setDragId(j.id); e.dataTransfer.effectAllowed = 'move'; e.dataTransfer.setData('text/plain', j.id); },
              onDragOver: (e: React.DragEvent) => { e.preventDefault(); setOverId(j.id); },
              onDrop: (e: React.DragEvent) => { e.preventDefault(); void drop(j.id); },
              onMove: (by: number) => {
                const ids = waiting.map((x) => x.id), at = ids.indexOf(j.id), to = at + by;
                if (to < 0 || to >= ids.length) return;
                [ids[at], ids[to]] = [ids[to], ids[at]];
                jobs.setData({ ...jobs.data!, active: [...running, ...review, ...ids.map((id) => waiting.find((x) => x.id === id)!)] });
                void act(() => post('/jobs/reorder', { ids }));
              },
              onDragEnd: () => { setDragId(null); setOverId(null); },
            }} />
          ))}
          {!waiting.length && <div className="empty small" style={{ padding: 16 }}>Nothing queued. New Jira tickets and Confluence tasks land here, and comments once you choose Start Work on them.</div>}
          {waiting.length > 0 && !up.filtered.length && <NoMatches clear={up.clear} />}
          <Pager page={up.page} size={up.size} total={up.filtered.length} shown={up.rows.length} setPage={up.setPage} />
        </div>
        <div className="card">
          <div className="card-head">
            <h2>History</h2>{hist && <span className="muted small">{hist.total} {histActive ? 'Matching' : 'Finished'}</span>}
            <span className="grow" />
            {!!hist?.total && <button className="btn sm ghost danger" onClick={async () => {
              const what = histActive ? `the ${hist.total} finished job${hist.total === 1 ? '' : 's'} matching your search and filters` : `all ${hist.total} finished job${hist.total === 1 ? '' : 's'}`;
              if (!confirm(`Clear ${what} from History? This can't be undone. Their chat threads are kept, and the tickets won't be picked up again.`)) return;
              const r = await act(() => post<{ removed: number }>('/jobs/history/clear', { q: hq, ...hv }));
              if (r) { setHpage(0); void loadHistory(); }
            }}><Icon name="trash" size={13} />{histActive ? 'Clear Matching' : 'Clear History'}</button>}
          </div>
          <TableBar q={hq} setQ={setHq} placeholder="Search Ticket, Title, Branch or Error" filters={histFilters} values={hv} setValue={(k, v) => setHv((x) => ({ ...x, [k]: v }))} active={histActive} clear={() => { setHq(''); setHv({}); }} />
          {(hist?.items ?? []).map((j) => <JobRow key={j.id} job={j} rules={ruleMap} approved={approved} />)}
          {hist && !hist.items.length && (histActive ? <NoMatches clear={() => { setHq(''); setHv({}); }} /> : <div className="empty small" style={{ padding: 16 }}>No Finished Jobs Yet</div>)}
          {!hist && <div className="empty"><span className="spinner" /></div>}
          {hist && <Pager page={hpage} size={HSIZE} total={hist.total} shown={hist.items.length} setPage={setHpage} loading={hloading} />}
        </div>
      </div>
    </div>
  );
}
