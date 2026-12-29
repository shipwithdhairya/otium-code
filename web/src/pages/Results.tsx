import { useMemo, useState, type ReactNode } from 'react';
import { post, useApi } from '../api';
import { act, Modal } from '../components/ui';
import { useTable, TableBar, NoMatches } from '../components/table';
import { navigate } from '../App';
import { reviewPath } from './Review';

type Pr = { pr_id: string; pr_url: string | null; state: string | null; created_at: number | null; repo: string | null };
type Ticket = { pipeline_id: string; issue_key: string; title: string; url: string | null; state: string; time_to_merge: number | null; worked: number;
  review_rounds: number; build_fixes: number; conflicts: number; failures: number; cost: number | null; thread_id: string | null; prs: Pr[] };
type Data = { tickets: Ticket[]; totals: { tickets: number; merged: number; first_time: number; time_to_merge: number | null; cost: number } };
type Need = { kind: string; job_id?: string; pipeline_id: string; issue_key: string; title?: string; thread_id?: string | null; url?: string | null; why: string };

const STATE: Record<string, [string, string]> = { running: ['Working', 'accent'], review: ['Needs Your Review', 'warn'], waiting: ['Waiting', ''], merged: ['Merged', 'ok'], open: ['PR Open', 'accent'], failed: ['Failed', 'err'], done: ['Done', ''] };
const span = (ms: number) => { const m = Math.round(ms / 60000); return m < 60 ? `${m}m` : m < 2880 ? `${Math.floor(m / 60)}h ${m % 60}m` : `${Math.round(m / 1440)} days`; };
const when = (t: number) => new Date(t).toLocaleString([], { dateStyle: 'medium', timeStyle: 'short' });
const name = (t: { title?: string; issue_key: string }) => (t.title ?? '').replace(`${t.issue_key}: `, '');
const id = (t: { pipeline_id: string; issue_key: string }) => `${t.pipeline_id}:${t.issue_key}`;
const PrLink = ({ p }: { p: Pr }) => (p.pr_url ? <a href={p.pr_url} target="_blank" rel="noreferrer"><b>#{p.pr_id}</b></a> : <b>#{p.pr_id}</b>);

/** The one button for what a ticket waits for. */
function NeedButton({ n }: { n: Need }) {
  if (n.kind === 'review') return <button className="btn sm primary" onClick={() => navigate('review', reviewPath(n.pipeline_id, n.issue_key))}>Review</button>;
  if (n.kind === 'planner') return <button className="btn sm primary" onClick={() => act(() => post(`/jobs/${n.job_id}/approve`))}>Approve</button>;
  if (n.kind === 'comments') return <button className="btn sm primary" onClick={() => navigate('comments')}>Decide</button>;
  if (n.kind === 'pr' && n.url) return <a className="btn sm" href={n.url} target="_blank" rel="noreferrer" data-external>Open PR</a>;
  return n.thread_id ? <button className="btn sm" onClick={() => navigate('chat', n.thread_id!)}>Open Thread</button> : <button className="btn sm" onClick={() => navigate('planner')}>Open Planner</button>;
}

function Card({ t, needs, open }: { t: Ticket; needs: Need[]; open: () => void }) {
  const line = t.state === 'merged' ? (t.time_to_merge != null ? `Merged in ${span(t.time_to_merge)}` : 'Merged') : t.state === 'open' || t.state === 'review' ? '' : STATE[t.state]?.[0] ?? t.state;
  return (
    <div className="card tk">
      <button className="tk-open" aria-haspopup="dialog" onClick={open}><b>{t.issue_key}</b><br />{name(t)}</button>
      {t.prs.map((p) => <div key={`${p.repo}${p.pr_id}`} className="small muted"><PrLink p={p} /> {p.repo}{p.created_at && <><br />{when(p.created_at)}</>}</div>)}
      {needs.map((n, i) => <div key={i} className="col" style={{ gap: 6 }}><span className="small">{n.why}</span><NeedButton n={n} /></div>)}
      {!needs.length && line && <div className="small muted">{line}</div>}
    </div>
  );
}

function Column({ title, list, first = 6, card }: { title: string; list: Ticket[]; first?: number; card: (t: Ticket) => ReactNode }) {
  const [shown, setShown] = useState(first);
  const more = list.length - shown;
  return (
    <section className="board-col">
      <h2>{title}<span>{list.length}</span></h2>
      {list.slice(0, shown).map(card)}
      {more > 0 && <button className="btn sm" style={{ alignSelf: 'flex-start' }} onClick={() => setShown(shown + 20)}>Show {Math.min(20, more)} More</button>}
    </section>
  );
}

function Details({ t, needs, close }: { t: Ticket; needs: Need[]; close: () => void }) {
  const rework = t.review_rounds + t.build_fixes + t.conflicts;
  const [label, tone] = STATE[t.state] ?? [t.state, ''];
  const facts = [['Time to Merge', t.time_to_merge != null && span(t.time_to_merge)], ['AI Work', t.worked > 0 && span(t.worked)], ['Rework', rework > 0 && `${rework} Round${rework === 1 ? '' : 's'}`], ['Failed Runs', t.failures > 0 && String(t.failures)], ['Usage', !!t.cost && `$${t.cost.toFixed(2)}`]].filter((f) => f[1]);
  return (
    <Modal side label={`${t.issue_key} Details`} onClose={close} title={<span className="row" style={{ gap: 10 }}>{t.issue_key}<span className={`pill ${tone}`}>{label}</span></span>}>
      <div style={{ fontSize: 17, fontWeight: 600, lineHeight: 1.35 }}>{name(t)}</div>
      {needs.map((n, i) => <div key={i} className="row" style={{ gap: 10 }}><span className="grow">{n.why}</span><NeedButton n={n} /></div>)}
      {!!facts.length && <dl className="tk-facts">{facts.map(([l, v]) => <div key={l as string} title={l === 'Usage' ? 'At API prices, not what a plan charges' : l === 'Rework' ? `Review comments: ${t.review_rounds}, failed builds: ${t.build_fixes}, conflicts: ${t.conflicts}` : undefined}><dt>{l}</dt><dd>{v}</dd></div>)}</dl>}
      {!!t.prs.length && <div><b>Pull Requests</b><ul className="tk-prs">{t.prs.map((p) => <li key={`${p.repo}${p.pr_id}`}><PrLink p={p} /><span className="grow">{p.repo}</span>{p.created_at && <span className="muted">{when(p.created_at)}</span>}{p.state && p.state !== t.state && <span className="muted">{p.state === 'merged' ? 'Merged' : p.state === 'open' ? 'Open' : 'Closed'}</span>}</li>)}</ul></div>}
      <div className="row wrap" style={{ gap: 8 }}>
        {t.thread_id && <button className="btn" onClick={() => navigate('chat', t.thread_id!)}>Open Thread</button>}
        {t.state === 'open' && <button className="btn" onClick={() => navigate('review', reviewPath(t.pipeline_id, t.issue_key))}>Changes</button>}
        {t.url && <a className="btn" href={t.url} target="_blank" rel="noreferrer" data-external>{t.url.includes('/wiki/') ? 'Open in Confluence' : 'Open in Jira'}</a>}
      </div>
    </Modal>
  );
}

export default function Results() {
  const [days, setDays] = useState(30);
  const [at, setAt] = useState<string | null>(null);
  const r = useApi<Data>(`/results/${days}`, ['jobs', 'prs']);
  const since = useMemo(() => Date.now() - 86400000, []);
  const all = useApi<{ needs: Need[] }>(`/summary/${since}`, ['jobs', 'prs', 'comments']).data?.needs ?? [];
  const needs = useMemo(() => { const m = new Map<string, Need[]>(); for (const n of all) m.set(id(n), [...(m.get(id(n)) ?? []), n]); return m; }, [all]);
  // What needs you is shown even when the ticket's jobs were cleared from the history.
  const tickets = useMemo(() => {
    if (!r.data) return undefined;
    const known = new Set(r.data.tickets.map(id));
    const rest = [...needs].filter(([k]) => !known.has(k)).map(([, [n]]): Ticket => ({ pipeline_id: n.pipeline_id, issue_key: n.issue_key, title: n.title ?? '', url: null, state: 'open', time_to_merge: null, worked: 0,
      review_rounds: 0, build_fixes: 0, conflicts: 0, failures: 0, cost: null, thread_id: n.thread_id ?? null, prs: [] }));
    return [...rest, ...r.data.tickets];
  }, [r.data, needs]);
  const t = useTable(tickets, { text: (x) => `${x.issue_key} ${x.title} ${x.prs.map((p) => `#${p.pr_id} ${p.repo ?? ''}`).join(' ')}`, id: String(days) });
  const of = (x: Ticket) => needs.get(id(x)) ?? [];
  const calm = t.filtered.filter((x) => !of(x).length);
  const is = (...s: string[]) => calm.filter((x) => s.includes(x.state));
  const card = (x: Ticket) => <Card key={id(x)} t={x} needs={of(x)} open={() => setAt(id(x))} />;
  const opened = tickets?.find((x) => id(x) === at);
  const n = r.data?.totals;
  return (
    <div className="page">
      <div className="page-head"><h1>Results</h1>
        {n && n.tickets > 0 && <span className="sub">{[`${n.merged} of ${n.tickets} Tickets Merged`, n.merged > 0 && `${n.first_time} Without Rework`, n.time_to_merge != null && `Usually in ${span(n.time_to_merge)}`].filter(Boolean).join(' · ')}{n.cost > 0 && <span title="Claude usage at API prices, not what a plan charges"> · ${n.cost.toFixed(2)} Usage</span>}</span>}
        <span className="grow" />
        <select aria-label="Period" value={days} onChange={(e) => setDays(+e.target.value)}><option value={7}>Last 7 Days</option><option value={30}>Last 30 Days</option><option value={90}>Last 90 Days</option><option value={3650}>All Time</option></select></div>
      <div className="page-body col" style={{ gap: 14 }}>
        <TableBar compact q={t.q} total={t.all.length} setQ={t.setQ} placeholder="Search Ticket, Title or PR Number" />
        {!r.data && <div className="empty">{r.error ?? <span className="spinner" />}</div>}
        {r.data && !t.all.length && <div className="empty small">No tickets were worked on in this period.</div>}
        {!!t.all.length && !t.filtered.length && <NoMatches clear={t.clear} />}
        {!!t.filtered.length && <div className="board">
          <Column title="Needs You" list={t.filtered.filter((x) => of(x).length)} first={20} card={card} />
          <Column title="Working" list={is('running', 'review', 'waiting')} card={card} />
          <Column title="PR Open" list={is('open')} card={card} />
          <Column title="Finished" list={is('merged', 'done', 'failed')} card={card} />
        </div>}
      </div>
      {opened && <Details t={opened} needs={of(opened)} close={() => setAt(null)} />}
    </div>
  );
}
