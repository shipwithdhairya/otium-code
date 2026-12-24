import { useState } from 'react';
import { api, post, useApi, type Job } from '../api';
import { navigate } from '../App';
import { Icon, act, toast } from './ui';

/** "From Branch" for a ticket that has no branch yet: the branch its new branch is created from (default: the repo's base). */
export function BaseBranchPicker({ jobId, repoId, value }: { jobId: string; repoId: string; value: string | null | undefined }) {
  const [list, setList] = useState<string[] | null>(null);
  const load = () => { if (!list) void api<string[]>(`/repos/${repoId}/branches`).then(setList).catch(() => setList([])); };
  const opts = list ?? (value ? [value] : []);
  return (
    <label className="row small" style={{ gap: 4 }} title="The branch this ticket's new branch is created from" onClick={(e) => e.stopPropagation()}>
      <span className="muted">From</span>
      <select className="mono small branch-pick" value={value ?? ''} onFocus={load} onMouseDown={load}
        onChange={(e) => act(() => post(`/jobs/${jobId}/base`, { base_branch: e.target.value || null }))}>
        <option value="">{list?.[0] ? `${list[0]} (Base)` : 'Base Branch'}</option>
        {opts.filter((b, i) => !(list && i === 0)).map((b) => <option key={b} value={b}>{b}</option>)}
      </select>
    </label>
  );
}

/** Merge a branch (default: the PR's target) into a ticket's branch; the agent resolves any conflicts, then it is pushed. */
export function ResolveConflicts({ pipelineId, issueKey, approved }: { pipelineId: string; issueKey: string; approved: boolean }) {
  const [open, setOpen] = useState(false);
  const [list, setList] = useState<string[] | null>(null);
  const [from, setFrom] = useState('');
  const show = () => {
    setOpen(true);
    if (!list) void api<string[]>(`/tickets/${encodeURIComponent(pipelineId)}/${encodeURIComponent(issueKey)}/branches`).then(setList).catch(() => setList([]));
  };
  const jobs = useApi<{ active: Job[] }>('/jobs', ['jobs']);
  // An update of this ticket that is waiting or running: show it instead of starting another.
  const busy = jobs.data?.active.find((j) => j.type === 'merge_update' && j.pipeline_id === pipelineId && j.issue_key === issueKey);
  const start = async () => {
    const r = await act(() => post<Job>('/jobs/merge', { pipeline_id: pipelineId, issue_key: issueKey, from: from || null }));
    if (!r) return;
    setOpen(false);
    void jobs.reload();
    if (r.thread_id) { toast(`Resolving ${issueKey}: follow it in its thread`); navigate('chat', r.thread_id); }
    else toast(`Queued: update ${issueKey} from ${from || 'its base branch'}. Its thread opens when it starts.`);
  };
  if (busy) return (
    <button className="btn sm ghost" onClick={() => (busy.thread_id ? navigate('chat', busy.thread_id) : navigate('planner'))}
      title={busy.status === 'running' ? 'The agent is merging and resolving conflicts now. Open its thread.' : 'Waiting in the Planner to run. Open the Planner.'}>
      <span className="spinner" />{busy.status === 'running' ? 'Resolving…' : 'Resolve Queued'}
    </button>
  );
  if (!approved) return null; // only after the approval, so reviewers see the change itself
  if (!open) return (
    <button className="btn sm ghost" onClick={show} title="Merge the latest base (or another branch) into this ticket's branch; the agent resolves conflicts">
      <Icon name="git" size={13} />Resolve Conflicts
    </button>
  );
  return (
    <span className="row conflict-pop" style={{ gap: 4 }}>
      <select className="mono small branch-pick" value={from} onChange={(e) => setFrom(e.target.value)} autoFocus>
        <option value="">{list === null ? 'Loading…' : 'Base Branch (PR Target)'}</option>
        {(list ?? []).map((b) => <option key={b} value={b}>{b}</option>)}
      </select>
      <button className="btn sm primary" onClick={start}>Merge In</button>
      <button className="btn sm ghost icon" aria-label="Cancel" onClick={() => setOpen(false)}><Icon name="x" size={12} /></button>
    </span>
  );
}
