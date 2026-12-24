import { useEffect, useState } from 'react';
import { save } from '@tauri-apps/plugin-dialog';
import { act } from '../components/ui';
import { api, post, useEvents } from '../api';
import { TableBar, Pager } from '../components/table';

type Row = { id: number; at: number; actor: string; action: string; target: string; detail: string };
const SIZE = 50;

export default function Audit() {
  const [q, setQ] = useState('');
  const [actor, setActor] = useState('');
  const [page, setPage] = useState(0);
  const [d, setD] = useState<{ rows: Row[]; total: number } | null>(null);
  const load = () => api<{ rows: Row[]; total: number }>('/audit', { body: { q, actor, page, size: SIZE } }).then(setD).catch(() => {});
  useEffect(() => { const t = setTimeout(load, q ? 250 : 0); return () => clearTimeout(t); }, [q, actor, page]);
  useEffect(() => setPage(0), [q, actor]);
  useEvents((e) => { if (e.type === 'invalidate' && e.topic === 'audit') void load(); });
  const active = !!q || !!actor;
  const out = async () => {
    const path = await save({ title: 'Export Audit Trail', defaultPath: 'otium-code-audit.csv', filters: [{ name: 'CSV', extensions: ['csv'] }] });
    if (path) await act(() => post('/audit/export', { path }), 'Audit trail exported');
  };
  return (
    <div className="page">
      <div className="page-head"><h1>Audit Trail</h1><span className="grow" /><button className="btn" onClick={out}>Export…</button></div>
      <div className="page-body"><div className="card">
        <TableBar q={q} setQ={setQ} placeholder="Search the Audit Trail" filters={[{ key: 'actor', label: 'People', options: [{ value: 'You', label: 'You' }, { value: 'Agent', label: 'Agent' }, { value: 'App', label: 'App' }] }]} values={{ actor }} setValue={(_k, v) => setActor(v)} active={active} clear={() => { setQ(''); setActor(''); }} />
        {!!d?.rows.length && <div style={{ overflowX: 'auto' }}><table className="data"><thead><tr><th>Time</th><th>Who</th><th>What</th><th>On</th><th>Detail</th></tr></thead>
          <tbody>{d.rows.map((r) => <tr key={r.id}><td className="nowrap">{new Date(r.at).toLocaleString()}</td><td className="nowrap">{r.actor}</td><td className="nowrap">{r.action}</td><td>{r.target}</td><td className="muted">{r.detail}</td></tr>)}</tbody></table></div>}
        {d && !d.rows.length && <div className="empty small">{active ? 'No matches.' : 'Nothing yet.'}</div>}
        {d && <Pager page={page} size={SIZE} total={d.total} shown={d.rows.length} setPage={setPage} />}
      </div></div>
    </div>
  );
}
