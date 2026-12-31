import React, { useEffect, useState } from 'react';
import { save as saveDialog } from '@tauri-apps/plugin-dialog';
import { api, del, post, put, timeAgo, useApi, useEvents } from '../api';
import { navigate } from '../App';
import { More, act, FolderInput, Icon, Modal, toast } from '../components/ui';
import { useTable, TableBar, Pager, NoMatches } from '../components/table';
import { revealItemInDir } from '@tauri-apps/plugin-opener';
import { THEMES, SYSTEM, applyTheme, savedTheme, type ThemeInfo } from '../theme';

/** A small picture of the app in a theme's colours: rail, a card with a running job, a button and status dots. */
function ThemePreview({ s }: { s: ThemeInfo['swatch'] }) {
  return (
    <div aria-hidden="true" style={{ height: 78, display: 'flex', background: s.bg, borderBottom: `1px solid ${s.line}` }}>
      <div style={{ width: 16, background: s.rail, borderRight: `1px solid ${s.line}`, display: 'flex', flexDirection: 'column', alignItems: 'center', gap: 4, paddingTop: 6 }}>
        <span style={{ width: 8, height: 8, borderRadius: 2, background: s.fg }} />
        <span style={{ width: 8, height: 8, borderRadius: 2, background: s.accent }} />
        <span style={{ width: 8, height: 3, borderRadius: 2, background: s.fg3 }} />
      </div>
      <div style={{ flex: 1, padding: 8, display: 'flex', flexDirection: 'column', gap: 6 }}>
        <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
          <span style={{ width: 44, height: 6, borderRadius: 3, background: s.fg }} />
          <span style={{ flex: 1 }} />
          <span style={{ width: 30, height: 12, borderRadius: 4, background: s.accent }} />
        </div>
        <div style={{ flex: 1, background: s.card, border: `1px solid ${s.line}`, borderRadius: 5, padding: '6px 7px', display: 'flex', flexDirection: 'column', gap: 5 }}>
          <span style={{ width: '70%', height: 5, borderRadius: 3, background: s.fg }} />
          <div style={{ display: 'flex', gap: 4, alignItems: 'center' }}>
            <span style={{ width: 26, height: 5, borderRadius: 3, background: s.fg3 }} />
            <span style={{ flex: 1 }} />
            <span style={{ width: 7, height: 7, borderRadius: 4, background: s.ok }} />
            <span style={{ width: 7, height: 7, borderRadius: 4, background: s.warn }} />
            <span style={{ width: 7, height: 7, borderRadius: 4, background: s.err }} />
          </div>
        </div>
      </div>
    </div>
  );
}

function Appearance({ onPick }: { onPick: (id: string) => void }) {
  const [cur, setCur] = useState(savedTheme());
  const pick = (id: string) => { applyTheme(id); setCur(id); onPick(id); };
  const light = THEMES.find((x) => x.id === 'daylight')!, dark = THEMES.find((x) => x.id === 'graphite-night')!;
  const card = (id: string, name: string, note: string, preview: React.ReactNode) => (
    <button key={id} type="button" className={`theme-card${cur === id ? ' sel' : ''}`} aria-pressed={cur === id} onClick={() => pick(id)}>
      {preview}
      <span className="theme-name">{name}{cur === id && <Icon name="check" size={13} />}</span>
      {note && <span className="theme-note">{note}</span>}
    </button>
  );
  const group = (kind: 'light' | 'dark') => THEMES.filter((x) => x.kind === kind).map((x) => card(x.id, x.name, '', <ThemePreview s={x.swatch} />));
  return (
    <div className="card">
      <div className="card-head"><h2>Appearance</h2></div>
      <div className="card-body col" style={{ gap: 14 }}>
        <div className="theme-grid">
          {card(SYSTEM, 'Match Windows', `${light.name} by day, ${dark.name} when Windows is dark.`,
            <div style={{ display: 'flex' }}><div style={{ flex: 1, overflow: 'hidden' }}><ThemePreview s={light.swatch} /></div><div style={{ flex: 1, overflow: 'hidden' }}><ThemePreview s={dark.swatch} /></div></div>)}
        </div>
        <div className="small muted">Light</div>
        <div className="theme-grid">{group('light')}</div>
        <div className="small muted">Dark</div>
        <div className="theme-grid">{group('dark')}</div>
      </div>
    </div>
  );
}


const FIELDS: { key: string; label: string; hint: string; placeholder?: string; type?: 'bool' | 'folder' }[] = [
  { key: 'claude_path', label: 'Claude Code CLI', hint: 'Command or full path to the claude executable.', placeholder: 'claude' },
  { key: 'codex_path', label: 'Codex CLI', hint: 'Command or full path to the codex executable (npm i -g @openai/codex).', placeholder: 'codex' },
  { key: 'default_cwd', label: 'Default Working Directory for New Threads', hint: '', placeholder: 'D:\\code', type: 'folder' },
  { key: 'poll_seconds', label: 'Check Jira / Confluence / PRs Every (Seconds)', hint: 'Minimum 30.', placeholder: '90' },
  { key: 'usage_threshold', label: 'Switch to the Fallback Account at Usage (%)', hint: 'Usage is what Claude Code and Codex reported on their last run.', placeholder: '95' },
  { key: 'chat_auto_fallback', label: 'Threads Fall Back to Other Accounts of the Same Provider Automatically', hint: "the providers' terms don't clearly allow moving between subscriptions to get past a limit", type: 'bool' },
  { key: 'summary_hour', label: 'Morning Summary From (Hour, 0 to 23)', hint: 'A notice once a day with what finished and what needs you. Enter off for none.', placeholder: '9' },
  { key: 'clean_env', label: 'Hide Secrets in Environment Variables From Agents', hint: 'variables named like a token, password or key are removed', type: 'bool' },
  { key: 'env_allow', label: 'Environment Variables Agents May Still See', hint: 'Names separated by commas, e.g. NPM_TOKEN.', placeholder: 'NPM_TOKEN' },
  { key: 'codex_network', label: 'Let Codex Use the Network in Auto Mode', hint: 'needed to install packages; Codex can read files anywhere on this PC, so a harmful ticket could make it send them out', type: 'bool' },
  { key: 'skill_guard', label: 'Skill Guard', hint: 'scans skills and plugins for malware before an agent uses them; when off, they are used without a check', type: 'bool' },
  { key: 'jira_comment_updates', label: 'Post a Jira Comment When a PR Is Opened or Updated', hint: 'Comments are posted as your Atlassian account.', type: 'bool' },
];
/** What people do change; the rest is under Advanced. */
const BASIC = ['default_cwd', 'summary_hour', 'chat_auto_fallback', 'skill_guard', 'jira_comment_updates'];
const DEFAULT_BOOL: Record<string, string> = { chat_auto_fallback: '1', skill_guard: '1', jira_comment_updates: '1' };

/** Backups; behind More the things that are rarely needed. */
function Backups({ folder }: { folder?: string }) {
  const backups = useApi<{ name: string; size: number; at: number }[]>('/backups', ['backups']);
  const update = useApi<{ enabled: boolean; version?: string; notes?: string }>('/update');
  const [report, setReport] = useState<string | null>(null);
  const [busy, setBusy] = useState('');
  const run = async (k: string, f: () => Promise<unknown>, ok?: string) => { setBusy(k); const r = await act(f, ok); setBusy(''); return r; };
  const why = (n: string) => n.endsWith('-daily.db') ? 'Daily' : n.endsWith('-before-update.db') ? 'Before an Update' : n.endsWith('-before-restore.db') ? 'Before a Restore' : 'Made by You';
  const saveReport = async () => {
    const path = await saveDialog({ title: 'Save Report', defaultPath: 'otium-code-report.txt', filters: [{ name: 'Text', extensions: ['txt'] }] });
    if (path && await act(() => post('/report', { path, text: report }))) { toast('Report saved'); setReport(null); }
  };
  return (
    <div className="card">
      <div className="card-head"><h2>Backups</h2><span className="grow" /><button className="btn sm" disabled={!!busy} onClick={() => run('backup', () => post('/backups'), 'Backup made')}>{busy === 'backup' && <span className="spinner" />}Back Up Now</button></div>
      <div className="card-body col" style={{ gap: 12 }}>
        {update.data?.version && <div className="row"><span className="grow">Version {update.data.version} is ready to install.</span><button className="btn sm primary" disabled={!!busy} onClick={() => run('update', () => post('/update'))}>{busy === 'update' && <span className="spinner" />}Install and Restart</button></div>}
        <span>Your data is copied every day and stays on this PC.</span>
        {!!backups.data?.length && <More title="Restore a Backup"><div style={{ maxHeight: 180, overflow: 'auto' }}>{backups.data.map((b) => (
          <div key={b.name} className="row small" style={{ padding: '3px 0' }}><span>{new Date(b.at).toLocaleString()}</span><span className="muted">{why(b.name)} · {(b.size / 1048576).toFixed(1)} MB · {timeAgo(b.at)}</span><span className="grow" />
            <button className="btn sm ghost" onClick={() => { if (confirm(`Go back to the backup of ${new Date(b.at).toLocaleString()}? Otium Code restarts. What changed since then is kept as another backup.`)) void act(() => post('/backups/restore', { name: b.name })); }}>Restore</button></div>
        ))}</div></More>}
        <More title="More">
          <div className="row"><span className="grow">Changes made by you, the agents and the app</span><button className="btn sm" onClick={() => navigate('audit')}>Open Audit Trail</button></div>
          <div className="row"><span className="grow">Text file for reporting a bug, without names, tokens or ticket titles</span>
            <button className="btn sm" disabled={!!busy} onClick={() => run('report', async () => setReport((await api<{ text: string }>('/report')).text))}>{busy === 'report' && <span className="spinner" />}Create Report</button></div>
          <div className="row"><span className="grow">Where your data is kept</span><button className="btn sm" disabled={!folder} onClick={() => act(() => revealItemInDir(folder!))}>Open Data Folder</button></div>
        </More>
      </div>
      {report !== null && <Modal title="Problem Report" onClose={() => setReport(null)} footer={<><button className="btn" onClick={() => setReport(null)}>Cancel</button><button className="btn primary" onClick={saveReport}>Save…</button></>}>
        <div className="small muted">Names, links, paths and tokens are taken out automatically. Read it, and change anything you don't want to share.</div>
        <textarea className="mono small" aria-label="Report" rows={18} value={report} onChange={(e) => setReport(e.target.value)} />
      </Modal>}
    </div>
  );
}

export default function Settings() {
  const s = useApi<Record<string, string>>('/settings', ['settings']);
  const info = useApi<{ dataDir: string; version?: string }>('/info');
  const logs = useApi<any[]>('/logs');
  const [live, setLive] = useState<any[]>([]);
  const [f, setF] = useState<Record<string, string>>({});
  useEffect(() => { if (s.data) setF(s.data); }, [s.data]);
  useEvents((e) => e.type === 'log' && setLive((l) => [...l.slice(-300), e]));
  const all = [...(logs.data ?? []), ...live].slice(-300).reverse();
  const t = useTable(all, { text: (l) => l.text, pageSize: 50, filters: [{ key: 'level', label: 'Levels', options: [{ value: 'error', label: 'Errors' }, { value: 'warn', label: 'Warnings' }, { value: 'info', label: 'Info' }], match: (l, v) => (l.level || 'info') === v }] });
  const field = (x: (typeof FIELDS)[number]) => x.type === 'bool' ? (
            <label key={x.key} className="check"><input type="checkbox" checked={(f[x.key] || DEFAULT_BOOL[x.key]) === '1'} onChange={(e) => setF({ ...f, [x.key]: e.target.checked ? '1' : '0' })} />{x.label}{x.hint && <span className="hint">— {x.hint}</span>}</label>
          ) : x.type === 'folder' ? (
            <label key={x.key} className="field">{x.label}<FolderInput value={f[x.key] ?? ''} placeholder={x.placeholder} onChange={(v) => setF({ ...f, [x.key]: v })} /></label>
          ) : (
            <label key={x.key} className="field">{x.label}<input value={f[x.key] ?? ''} placeholder={x.placeholder} onChange={(e) => setF({ ...f, [x.key]: e.target.value })} />{x.hint && <span className="hint">{x.hint}</span>}</label>
          );
  return (
    <div className="page">
      <div className="page-head"><h1>Settings</h1>{info.data?.version && <span className="sub">Version {info.data.version}</span>}<span className="grow" /><button className="btn primary" onClick={() => act(() => put('/settings', f), 'Saved')}>Save</button></div>
      <div className="page-body col" style={{ gap: 18, maxWidth: 980 }}>
        <Appearance onPick={(id) => { setF((x) => ({ ...x, theme: id })); void put('/settings', { theme: id }).catch(() => {}); }} />
        <div className="card card-body col" style={{ gap: 14 }}>
          {FIELDS.filter((x) => BASIC.includes(x.key)).map(field)}
          <More title="Advanced">{FIELDS.filter((x) => !BASIC.includes(x.key) && (x.key !== 'env_allow' || f.clean_env === '1')).map(field)}</More>
        </div>
        <Backups folder={info.data?.dataDir} />
        <More title="Activity Log"><div className="card">
          <div className="card-head"><h2>Activity Log</h2><span className="muted small">{all.length} Entries</span><span className="grow" />
            {!!all.length && <button className="btn sm ghost danger" onClick={async () => { if (!confirm('Clear the activity log? This can\'t be undone.')) return; await act(() => del('/logs')); setLive([]); void logs.reload(); }}><Icon name="trash" size={13} />Clear Log</button>}
          </div>
          {<TableBar q={t.q} total={t.all.length} setQ={t.setQ} placeholder="Search the Log" filters={t.filters} values={t.values} setValue={t.setValue} active={t.active} clear={t.clear} />}
          <div style={{ maxHeight: 420, overflow: 'auto', padding: '6px 12px' }} className="mono small">
            {!!all.length && !t.filtered.length && <NoMatches clear={t.clear} />}
            {t.rows.map((l, i) => <div key={i} style={{ color: l.level === 'error' ? 'var(--err)' : l.level === 'warn' ? 'var(--warn)' : 'var(--fg-2)' }}>{new Date(l.at).toLocaleTimeString()} {l.text}</div>)}
            {!all.length && <div className="muted">Nothing Yet</div>}
          </div>
          <Pager page={t.page} size={t.size} total={t.filtered.length} shown={t.rows.length} setPage={t.setPage} />
        </div></More>
      </div>
    </div>
  );
}
