import { useEffect, useMemo, useRef, useState } from 'react';
import { post, useApi, type AiAccount, type Job, type Thread } from '../api';
import { Icon, act } from './ui';
import { navigate } from '../App';

/** Opens the Ctrl K menu from anywhere (e.g. the "Search or Run a Command" button). */
export const openCommandMenu = () => window.dispatchEvent(new Event('agentdeck:cmdk'));

type Item = { id: string; group: string; label: string; key?: string; meta?: string; hint?: string; run: () => void | Promise<unknown> };

const JOB_STATUS: Record<string, string> = { running: 'Running', review: 'Needs Your Review', queued: 'Queued', pending_approval: 'Needs Approval' };

export default function CommandMenu() {
  const [open, setOpen] = useState(false);
  const [q, setQ] = useState('');
  const [pick, setPick] = useState(0);
  const listRef = useRef<HTMLDivElement>(null);
  const threads = useApi<Thread[]>(open ? '/threads' : null, ['threads']);
  const jobs = useApi<{ active: Job[]; paused: boolean }>(open ? '/jobs' : null, ['jobs']);
  const accounts = useApi<AiAccount[]>(open ? '/ai-accounts' : null, ['accounts']);

  useEffect(() => {
    const show = () => { setQ(''); setPick(0); setOpen(true); };
    const key = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') { e.preventDefault(); setOpen((o) => { if (!o) { setQ(''); setPick(0); } return !o; }); }
    };
    window.addEventListener('agentdeck:cmdk', show);
    window.addEventListener('keydown', key);
    return () => { window.removeEventListener('agentdeck:cmdk', show); window.removeEventListener('keydown', key); };
  }, []);

  const close = () => setOpen(false);
  const items: Item[] = useMemo(() => {
    const out: Item[] = [];
    const go = (page: string, arg?: string) => () => navigate(page, arg);
    for (const j of jobs.data?.active ?? []) {
      out.push({ id: 'j' + j.id, group: 'Planner', key: j.issue_key ?? undefined, label: j.title.replace(/^[A-Z][A-Z0-9]+-\d+:?\s*/, ''), meta: JOB_STATUS[j.status] ?? j.status,
        run: j.thread_id ? go('chat', j.thread_id) : go('planner') });
    }
    for (const t of threads.data ?? []) {
      if (t.job_id && (jobs.data?.active ?? []).some((j) => j.thread_id === t.id)) continue;
      out.push({ id: 't' + t.id, group: 'Threads', label: t.title, meta: t.status === 'running' ? 'Running' : undefined, run: go('chat', t.id) });
    }
    const first = accounts.data?.find((a) => !a.limited) ?? accounts.data?.[0];
    out.push(
      { id: 'a-new', group: 'Actions', label: 'New Thread', hint: 'Ctrl N', run: async () => { const t = await act(() => post<Thread>('/threads', { title: 'New thread', ai_account_id: first?.id ?? null })); if (t) navigate('chat', t.id); } },
      { id: 'a-poll', group: 'Actions', label: 'Check Jira, Confluence and PRs Now', run: () => act(() => post('/poll'), 'Checked Jira, Confluence and PRs') },
      { id: 'a-pause', group: 'Actions', label: jobs.data?.paused ? 'Resume Planner' : 'Pause Planner', run: () => act(() => post('/jobs/pause', { paused: !jobs.data?.paused })) },
      { id: 'g-chat', group: 'Go To', label: 'Threads', hint: 'Ctrl 1', run: go('chat') },
      { id: 'g-planner', group: 'Go To', label: 'Planner', hint: 'Ctrl 2', run: go('planner') },
      { id: 'g-comments', group: 'Go To', label: 'Comments', hint: 'Ctrl 3', run: go('comments') },
      { id: 'g-prs', group: 'Go To', label: 'Pull Requests', hint: 'Ctrl 4', run: go('prs') },
      { id: 'g-atl', group: 'Go To', label: 'Jira & Confluence', hint: 'Ctrl 5', run: go('atlassian') },
      { id: 'g-graph', group: 'Go To', label: 'Projects', hint: 'Ctrl 6', run: go('graph') },
      { id: 'g-conn', group: 'Go To', label: 'Connections', hint: 'Ctrl 7', run: go('connections') },
      { id: 'g-res', group: 'Go To', label: 'Results', hint: 'Ctrl 8', run: go('results') },
      { id: 'g-skills', group: 'Go To', label: 'Skills', hint: 'Ctrl 9', run: go('skills') },
      { id: 'g-audit', group: 'Go To', label: 'Audit Trail', run: go('audit') },
      { id: 'g-setup', group: 'Go To', label: 'Setup', run: go('setup') },
      { id: 'g-keys', group: 'Actions', label: 'Keyboard Shortcuts', hint: '?', run: () => { window.dispatchEvent(new Event('agentdeck:keys')); } },
      { id: 'g-set', group: 'Go To', label: 'Settings', run: go('settings') },
    );
    return out;
  }, [threads.data, jobs.data, accounts.data]);

  const shown = useMemo(() => {
    const s = q.trim().toLowerCase();
    if (!s) return items.filter((i) => i.group !== 'Threads' || items.indexOf(i) < 40);
    return items.filter((i) => `${i.key ?? ''} ${i.label} ${i.group}`.toLowerCase().includes(s));
  }, [items, q]);
  useEffect(() => setPick(0), [q]);
  useEffect(() => { listRef.current?.querySelector('.cmdk-item.on')?.scrollIntoView({ block: 'nearest' }); }, [pick]);

  if (!open) return null;
  const run = (i?: Item) => { if (!i) return; close(); void i.run(); };
  let lastGroup = '';
  return (
    <div className="cmdk-back" onMouseDown={(e) => e.target === e.currentTarget && close()}>
      <div className="cmdk" role="dialog" aria-label="Command menu">
        <label className="cmdk-input">
          <Icon name="search" size={17} color="var(--fg-3)" />
          <input autoFocus aria-label="Search or run a command" placeholder="Search threads and tickets, or run a command" value={q} onChange={(e) => setQ(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'ArrowDown') { e.preventDefault(); setPick((p) => Math.min(p + 1, shown.length - 1)); }
              if (e.key === 'ArrowUp') { e.preventDefault(); setPick((p) => Math.max(p - 1, 0)); }
              if (e.key === 'Enter') { e.preventDefault(); run(shown[pick]); }
              if (e.key === 'Escape') { e.preventDefault(); close(); }
            }} />
          <span className="kbd">Esc</span>
        </label>
        <div className="cmdk-list" ref={listRef}>
          {shown.map((i, n) => {
            const head = i.group !== lastGroup ? <div className="cmdk-group">{i.group}</div> : null;
            lastGroup = i.group;
            return (
              <div key={i.id}>
                {head}
                <div className={`cmdk-item ${n === pick ? 'on' : ''}`} onMouseMove={() => setPick(n)} onMouseDown={(e) => { e.preventDefault(); run(i); }}>
                  {i.key && <span className="key">{i.key}</span>}
                  <span className="lbl">{i.label}</span>
                  {i.meta && <span className="meta">{i.meta}</span>}
                  {i.hint && <span className="kbd">{i.hint}</span>}
                </div>
              </div>
            );
          })}
          {!shown.length && <div className="empty small">Nothing matches “{q}”</div>}
        </div>
        <div className="cmdk-foot"><span>↑ ↓ Move</span><span>Enter Open</span><span>Esc Close</span></div>
      </div>
    </div>
  );
}
