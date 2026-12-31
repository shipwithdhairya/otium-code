import { useMemo, useState, type ReactNode } from 'react';
import { act, FolderInput, Icon, Modal, ProviderPill, toast } from '../components/ui';
import { api, del, post, useApi, type AiAccount } from '../api';
import { Pager, TableBar } from '../components/table';

type Verdict = 'blocked' | 'look' | 'nothing';
type Finding = { bad: boolean; what: string; count: number; files: string[] };
type Item = { kind: 'skill' | 'plugin'; name: string; folder: string; verdict: Verdict; findings: Finding[]; files: number; digest: string };
type Scan = { id: string; source: string; commit_sha: string; verdict: Verdict; items: Item[]; elsewhere: { name: string; source: string }[]; created_at: number };
type Install = { id: string; source: string; commit_sha: string; account_id: string; kind: string; name: string; path: string; verdict: Verdict; created_at: number };
type Seen = { path: string; name: string; place: string; digest: string; verdict: Verdict; findings: Finding[]; news: number; allowed: string | null; checked_at: number };
type Review = { digest: string; account: string; provider: string; verdict: 'fine' | 'look' | 'danger'; summary: string; concerns: { why: string; file: string | null; quote: string | null }[]; missed: string[]; created_at: number };
type Target = { name: string; body: Record<string, string>; key: string };
/** The same skill, unchanged, in several folders of one account is one row. */
type Group = Seen & { paths: string[] };
type View = { reviews: Review[]; scans: Scan[]; installs: Install[]; seen: Seen[]; checked_at: number | null; on: boolean };

type Overall = 'blocked' | 'danger' | 'look' | 'runs' | 'fine' | 'nothing';
const OVERALL: Record<Overall, [string, string, string]> = {
  blocked: ['Blocked', 'err', 'Known malware, or something that can\'t be checked'],
  danger: ['Dangerous', 'err', 'The AI review found instructions or code that work against you'],
  look: ['Warning', 'warn', 'Something in it is unusual. Open it to see what.'],
  runs: ['Runs Code', 'accent', 'It starts programs or commands of its own. Many plugins do; use it if you trust where it comes from.'],
  fine: ['No Warnings', 'ok', 'Neither the scan nor the AI found anything. That is no proof that it is safe.'],
  nothing: ['No Warnings', '', 'The scan found nothing. No AI has read it yet.'],
};
const RANK: Overall[] = ['blocked', 'danger', 'look', 'runs', 'nothing', 'fine'];
/** What plugins commonly do by design. Everything else the scan reports is a warning. */
const RUNS: Record<string, string> = {
  'starts an MCP server': 'Starts a tool server for the agent (MCP)',
  'starts a language server': 'Starts a language server',
  'adds hooks: commands that run by themselves': 'Runs commands by itself while the agent works (hooks)',
  'runs a command when loaded': 'Runs a command when the agent loads it',
  'ships its own node_modules': 'Brings its own code packages (node_modules)',
  'runs a prepare script': 'Runs a script when its packages are installed',
};
const PLAIN: Record<string, string> = {
  'very long or scrambled code': 'Has code that is too dense to read',
  'hidden code that is unpacked and run': 'May unpack and run hidden code',
  'downloads and runs something': 'Mentions downloading something and running it straight away',
  'invisible characters': 'Has invisible characters, which can hide text',
  'very large file, only its start was searched': 'Has a file too large to check in full',
  'instructions in a hidden comment': 'Has instructions in a hidden comment',
};
const say = (f: Finding) => RUNS[f.what] ?? PLAIN[f.what] ?? f.what.charAt(0).toUpperCase() + f.what.slice(1);
const warnings = (list: Finding[]) => list.filter((f) => f.bad || !RUNS[f.what]).sort((a, b) => Number(b.bad) - Number(a.bad));
const runs = (list: Finding[]) => list.filter((f) => !f.bad && RUNS[f.what]);
/** The scan and the AI review as one answer: the worse of the two. */
const overall = (x: { verdict: Verdict; findings: Finding[] }, r?: Review): Overall => {
  if (x.verdict === 'blocked') return 'blocked';
  if (r?.verdict === 'danger') return 'danger';
  if (r?.verdict === 'look' || (x.verdict === 'look' && (warnings(x.findings).length > 0 || !x.findings.length))) return 'look';
  return x.verdict === 'look' ? 'runs' : r ? 'fine' : 'nothing';
};
/** The one line that explains the result without opening anything. */
const reason = (x: { verdict: Verdict; findings: Finding[] }, r?: Review) => {
  const all = [...warnings(x.findings).filter((f) => f.bad).map(say), ...(r && r.verdict !== 'fine' ? r.concerns.length ? r.concerns.map((c) => c.why) : [r.summary] : []), ...warnings(x.findings).filter((f) => !f.bad).map(say)];
  const list = all.length ? all : runs(x.findings).map(say);
  return list.length ? `${list[0]}${list.length > 1 ? ` (+${list.length - 1} more)` : ''}` : r?.summary ?? '';
};
const Result = ({ v }: { v: Overall }) => <span className={`pill ${OVERALL[v][1]}`} title={OVERALL[v][2]}>{OVERALL[v][0]}</span>;

const Files = ({ list }: { list: Finding[] }) => (
  <details className="more small"><summary><Icon name="right" size={11} />Show Files</summary>
    <div className="body" style={{ gap: 6 }}>{list.map((f) => <div key={f.what}><div>{say(f)}</div><div className="muted mono" style={{ overflowWrap: 'anywhere' }}>{f.files.join(', ')}{f.count > f.files.length && ` and ${f.count - f.files.length} more`}</div></div>)}</div></details>
);
/** Everything known about one skill: the AI review first, then the scan's warnings, then what it runs. */
function Report({ x, review: r }: { x: { verdict: Verdict; findings: Finding[] }; review?: Review }) {
  const warn = warnings(x.findings), run = runs(x.findings);
  return (
    <div className="sk-report">
      {r && <section className={{ fine: 'ok', look: 'warn', danger: 'err' }[r.verdict]}>
        <h4 title={`${r.account}, ${new Date(r.created_at).toLocaleString()}`}>AI Review: {{ fine: 'No Warnings', look: 'Warning', danger: 'Dangerous' }[r.verdict]}</h4>
        <p>{r.summary}</p>
        {r.concerns.length > 0 && <ul>{r.concerns.map((c, n) => <li key={n}><b>{c.why}</b>{c.quote && <q title={c.file ?? ''}>{c.quote}</q>}</li>)}</ul>}
        {r.missed.length > 0 && <details className="more small"><summary><Icon name="right" size={11} />{r.missed.length} {r.missed.length === 1 ? 'file was' : 'files were'} not read in full</summary><div className="body muted mono" style={{ overflowWrap: 'anywhere' }}>{r.missed.join(', ')}</div></details>}
      </section>}
      {warn.length > 0 && <section className={x.verdict === 'blocked' ? 'err' : 'warn'}>
        <h4>{x.verdict === 'blocked' ? 'Why It Is Blocked' : warn.length === 1 ? 'Scan Warning' : 'Scan Warnings'}</h4>
        <ul>{warn.map((f) => <li key={f.what}>{say(f)}</li>)}</ul>
        <Files list={warn} />
      </section>}
      {run.length > 0 && <section>
        <h4>What It Runs</h4>
        <ul>{run.map((f) => <li key={f.what}>{say(f)}</li>)}</ul>
        <Files list={run} />
      </section>}
      {!r && !x.findings.length && <span className="muted">The scan found nothing.</span>}
    </div>
  );
}
/** One skill as a row: its name, its result and why. The arrow opens the report and the actions. */
function Row({ name, note, title, x, review, open, toggle, pills, end, children }: { name: string; note: string; title?: string; x: { verdict: Verdict; findings: Finding[] }; review?: Review; open: boolean; toggle: () => void; pills?: ReactNode; end?: ReactNode; children: ReactNode }) {
  const v = overall(x, review), why = reason(x, review);
  return (
    <div className="sk-row">
      <div className="row">
        <button className="btn ghost sm" aria-expanded={open} aria-label={`Details of ${name}`} onClick={toggle}><Icon name={open ? 'down' : 'right'} size={13} /></button>
        <div className="grow sk-name" onClick={toggle}><div className="ellipsis" title={title}><b>{name}</b> <span className="small muted">{note}</span></div>{!open && why && <div className={`small ellipsis ${v === 'blocked' || v === 'danger' ? 'bad' : 'muted'}`} title={why}>{why}</div>}</div>
        {pills}<Result v={v} />{end}
      </div>
      {open && <div className="sk-open"><Report x={x} review={review} /><div className="row">{children}</div></div>}
    </div>
  );
}
const SIZE = 25;

export default function Skills() {
  const view = useApi<View>('/skills', ['skills']);
  const accounts = useApi<AiAccount[]>('/ai-accounts', ['accounts']);
  const [source, setSource] = useState('');
  const [busy, setBusy] = useState('');
  const [open, setOpen] = useState<string | null>(null);
  const [shown, setShown] = useState<Record<string, boolean>>({});
  const [adding, setAdding] = useState<{ scan: Scan; item: Item } | null>(null);
  const [q, setQ] = useState('');
  const [state, setState] = useState('');
  const [page, setPage] = useState(0);
  const [sure, setSure] = useState<{ seen: Group; action: 'allow' | 'aside' } | null>(null);
  const [asking, setAsking] = useState<Target | null>(null);
  const [moving, setMoving] = useState(false);
  const d = view.data;
  const reviews = useMemo(() => new Map((d?.reviews ?? []).map((r) => [r.digest, r])), [d?.reviews]);
  const name = (id: string) => accounts.data?.find((a) => a.id === id)?.label ?? 'Removed account';

  const scan = async (from: string) => {
    if (!from.trim() || busy) return;
    setBusy('scan');
    const r = await act(() => post<{ id: string }>('/skills/scan', { source: from.trim() }));
    setBusy('');
    if (r) { setSource(''); setOpen(r.id); }
  };
  const check = async () => { setBusy('check'); await act(() => post('/skills/check'), 'Every skill was checked'); setBusy(''); };
  const groups = useMemo(() => {
    const m = new Map<string, Group>();
    for (const x of d?.seen ?? []) {
      const k = [x.name, x.place, x.digest, x.news, x.allowed === x.digest].join('|'), g = m.get(k);
      if (g) g.paths.push(x.path); else m.set(k, { ...x, paths: [x.path] });
    }
    const rank = (x: Group) => RANK.indexOf(overall(x, reviews.get(x.digest)));
    return [...m.values()].sort((a, b) => b.news - a.news || rank(a) - rank(b) || a.name.localeCompare(b.name));
  }, [d?.seen, reviews]);
  const seen = useMemo(() => groups.filter((x) => {
    const v = overall(x, reviews.get(x.digest));
    return (!q || `${x.name} ${x.place} ${x.paths.join(' ')}`.toLowerCase().includes(q.toLowerCase())) && (!state || (state === 'new' ? !!x.news : state === 'nothing' ? v === 'nothing' || v === 'fine' : v === state));
  }), [groups, q, state, reviews]);
  const rows = seen.slice(page * SIZE, (page + 1) * SIZE);
  const decide = async (x: Group, action: string) => { for (const path of x.paths) if (!(await act(() => post('/skills/decide', { path, digest: x.digest, action })))) break; };
  const flip = (k: string, now: boolean) => setShown((o) => ({ ...o, [k]: !now }));

  return (
    <div className="page">
      <div className="page-head"><h1>Skills</h1><span className="sub ellipsis">{d && !d.on ? 'Skill Guard Is Off' : 'Checked by Skill Guard'}</span></div>
      <div className="page-body"><div className="col" style={{ gap: 14 }}>
        <div className="card">
          <div className="card-head"><h2 className="grow">Add a Skill or Plugin</h2></div>
          <div className="card-body col">
            <form className="row" onSubmit={(e) => { e.preventDefault(); void scan(source); }}>
              <div className="grow"><FolderInput value={source} onChange={setSource} placeholder="owner/repo, a Git address, or a folder" /></div>
              <button className="btn primary" disabled={!source.trim() || !!busy}>{busy === 'scan' ? <><span className="spinner" />Scanning…</> : 'Scan'}</button>
            </form>
            <span className="small muted">Nothing in it is run. A clean scan is no proof that a skill is safe.</span>
          </div>
          {d?.scans.map((s) => (
            <div key={s.id} style={{ borderTop: '1px solid var(--line)', padding: '10px 16px' }}>
              <div className="row">
                <button className="btn ghost sm" aria-expanded={open === s.id} onClick={() => setOpen(open === s.id ? null : s.id)}><Icon name={open === s.id ? 'down' : 'right'} size={13} /></button>
                <span className="mono grow ellipsis" title={s.source}>{s.source}{s.commit_sha && <span className="muted"> · {s.commit_sha.slice(0, 7)}</span>}</span>
                <span className="small muted">{new Date(s.created_at).toLocaleString()}</span>
                {s.verdict === 'blocked' ? <Result v="blocked" /> : s.items.length > 0 && <Result v={s.items.map((it) => overall(it, reviews.get(it.digest))).sort((a, b) => RANK.indexOf(a) - RANK.indexOf(b))[0]} />}
                <button className="btn ghost icon" aria-label="Forget this scan" title="Forget This Scan" onClick={() => act(() => del(`/skills/scan/${s.id}`))}><Icon name="trash" size={14} /></button>
              </div>
              {open === s.id && <div className="sk-items">
                {s.verdict === 'blocked' && <div className="small" style={{ color: 'var(--err)' }}>This matches known malware or can't be checked. Nothing in it can be installed.</div>}
                {s.items.map((it) => {
                  const k = s.id + it.kind + it.name, r = reviews.get(it.digest), isOpen = shown[k] ?? s.items.length === 1;
                  return (
                    <Row key={k} name={it.name} note={it.kind === 'plugin' ? 'Plugin' : ''} x={it} review={r} open={isOpen} toggle={() => flip(k, isOpen)}
                      end={it.verdict !== 'blocked' && s.verdict !== 'blocked' && <button className="btn sm" onClick={() => setAdding({ scan: s, item: it })}>{['look', 'danger'].includes(overall(it, r)) ? 'Install Anyway…' : 'Install…'}</button>}>
                      <button className="btn sm" onClick={() => setAsking({ name: it.name, key: k, body: { scan_id: s.id, kind: it.kind, name: it.name } })}>{r ? 'Review Again…' : 'AI Review…'}</button>
                    </Row>
                  );
                })}
                {s.elsewhere.length > 0 && <div className="small muted">Kept in other repositories; scan them on their own: {s.elsewhere.slice(0, 30).map((x) => <button key={x.name} className="btn ghost sm" disabled={!!busy} onClick={() => void scan(x.source)}>{x.name} ({x.source})</button>)}{s.elsewhere.length > 30 && ` and ${s.elsewhere.length - 30} more`}</div>}
              </div>}
            </div>
          ))}
        </div>

        {!!d?.installs.length && <div className="card">
          <div className="card-head"><h2 className="grow">Installed Here</h2></div>
          <div style={{ overflowX: 'auto' }}><table className="data"><thead><tr><th>Name</th><th>Kind</th><th>Account</th><th>From</th><th /></tr></thead><tbody>
            {d.installs.map((x) => <tr key={x.id}><td><b>{x.name}</b></td><td>{x.kind === 'plugin' ? 'Plugin' : 'Skill'}</td><td>{name(x.account_id)}</td><td className="mono small">{x.source}{x.commit_sha && ` · ${x.commit_sha.slice(0, 7)}`}</td>
              <td><button className="btn sm" onClick={() => act(() => del(`/skills/install/${x.id}`), `${x.name} was removed`)}>Remove</button></td></tr>)}
          </tbody></table></div>
        </div>}

        <div className="card">
          <div className="card-head"><h2 className="grow">Already on This PC</h2><span className="small muted">{d?.checked_at ? `Checked ${new Date(d.checked_at).toLocaleString()}` : 'Not checked yet'}</span><button className="btn sm" disabled={!!busy} onClick={check}>{busy === 'check' ? <><span className="spinner" />Checking…</> : 'Check Now'}</button></div>
          <TableBar q={q} total={groups.length} setQ={(x) => { setQ(x); setPage(0); }} placeholder="Search Skills" filters={[{ key: 'state', label: 'Results', options: [{ value: 'new', label: 'New or Changed' }, { value: 'blocked', label: 'Blocked' }, { value: 'danger', label: 'Dangerous' }, { value: 'look', label: 'Warning' }, { value: 'runs', label: 'Runs Code' }, { value: 'nothing', label: 'No Warnings' }] }]} values={{ state }} setValue={(_k, v) => { setState(v); setPage(0); }} active={!!q || !!state} clear={() => { setQ(''); setState(''); setPage(0); }} />
          {rows.map((x) => {
            const stopped = x.verdict === 'blocked' && x.allowed !== x.digest;
            const k = x.paths[0], r = reviews.get(x.digest), isOpen = shown[k] ?? stopped;
            return (
              <Row key={k} name={x.name} note={groups.some((g) => g.name === x.name && g.place !== x.place) ? x.place : ''} title={x.paths.join('\n')} x={x} review={r} open={isOpen} toggle={() => flip(k, isOpen)}
                pills={<>{!!x.news && <span className="pill accent">New or Changed</span>}{x.verdict === 'blocked' && !stopped && <span className="pill warn">Allowed by You</span>}</>}>
                <button className="btn sm" onClick={() => setAsking({ name: x.name, key: k, body: { path: x.path } })}>{r ? 'Review Again…' : 'AI Review…'}</button>
                {stopped && <button className="btn sm" onClick={() => setSure({ seen: x, action: 'allow' })}>Allow…</button>}
                {!!x.news && !stopped && <button className="btn sm" onClick={() => decide(x, 'reviewed')}>Mark as Reviewed</button>}
                {(stopped || !!x.news) && <button className="btn sm" onClick={() => setSure({ seen: x, action: 'aside' })}>Set Aside…</button>}
              </Row>
            );
          })}
          {d && !rows.length && <div className="empty small">{q || state ? 'No matches.' : d.checked_at ? 'No skills in your accounts or repositories.' : 'Not checked yet. Press Check Now.'}</div>}
          {seen.length > SIZE && <Pager page={page} size={SIZE} total={seen.length} shown={rows.length} setPage={setPage} />}
        </div>
      </div></div>
      {adding && <Add scan={adding.scan} item={adding.item} review={reviews.get(adding.item.digest)} accounts={accounts.data ?? []} onClose={() => setAdding(null)} />}
      {asking && <Ask target={asking} accounts={accounts.data ?? []} onClose={(done) => { if (done) setShown((o) => ({ ...o, [asking.key]: true })); setAsking(null); }} />}
      {sure && <Modal title={sure.action === 'allow' ? 'Allow a Blocked Skill?' : 'Set This Skill Aside?'} onClose={() => setSure(null)} footer={<><button className="btn" disabled={moving} onClick={() => setSure(null)}>Cancel</button>
        <button className={`btn ${sure.action === 'allow' ? 'danger' : 'primary'}`} disabled={moving} onClick={async () => { setMoving(true); try { await decide(sure.seen, sure.action); } finally { setMoving(false); setSure(null); } }}>{moving ? <><span className="spinner" />{sure.action === 'allow' ? 'Allowing…' : 'Moving…'}</> : sure.action === 'allow' ? 'Allow This Version' : 'Set Aside'}</button></>}>
        <p><b>{sure.seen.name}</b> in {sure.seen.place}{sure.seen.paths.length > 1 && `, all ${sure.seen.paths.length} copies`}</p>
        {sure.action === 'allow' ? <><Report x={sure.seen} /><p>Agents will be able to load it. Only do this if you know why it was blocked and are sure it is a mistake. If any file changes, it is blocked again.</p></>
          : <p>Its folder is moved out of use, to <span className="mono">skills\removed</span> in the app's data folder. Nothing is deleted. If it came from a Git repository, the repository will show it as deleted.</p>}
        <p className="small mono muted" style={{ overflowWrap: 'anywhere' }}>{sure.seen.paths.map((x) => <span key={x} style={{ display: 'block' }}>{x}</span>)}</p>
      </Modal>}
    </div>
  );
}

function Ask({ target, accounts, onClose }: { target: Target; accounts: AiAccount[]; onClose: (done?: boolean) => void }) {
  const [id, setId] = useState(accounts.find((a) => !a.limited)?.id ?? accounts[0]?.id ?? '');
  const [busy, setBusy] = useState(false);
  const go = async () => {
    setBusy(true);
    const r = await act(() => post('/skills/review', { ...target.body, account_id: id }));
    setBusy(false);
    if (r) onClose(true);
  };
  return (
    <Modal title={`AI Review of ${target.name}`} onClose={() => onClose()} footer={<><button className="btn" onClick={() => onClose()}>{busy ? 'Close' : 'Cancel'}</button><button className="btn primary" disabled={busy || !id} onClick={go}>{busy ? <><span className="spinner" />Reading…</> : 'Start Review'}</button></>}>
      <p>An AI reads the skill's instructions and code, and says what looks wrong. It finds harmful instructions that the scan doesn't know, but it can be mistaken.</p>
      <label className="field">Account<select value={id} disabled={busy} onChange={(e) => setId(e.target.value)}>{accounts.map((a) => <option key={a.id} value={a.id}>{a.label}{a.limited ? ' (Limited)' : ''}</option>)}</select></label>
      <p className="small muted">The skill's text is sent to that account's provider and uses a little of your plan. The AI can't open files, run commands or go online, so the skill can't use it against you.{busy && ' You can close this; the result appears on the page.'}</p>
    </Modal>
  );
}

function Add({ scan, item, review, accounts, onClose }: { scan: Scan; item: Item; review?: Review; accounts: AiAccount[]; onClose: () => void }) {
  const fits = accounts.filter((a) => item.kind === 'skill' || a.provider === 'claude');
  const [on, setOn] = useState<string[]>(fits.length === 1 ? [fits[0].id] : []);
  const [ok, setOk] = useState(false);
  const [busy, setBusy] = useState(false);
  const look = item.verdict === 'look' || (!!review && review.verdict !== 'fine');
  const go = async () => {
    setBusy(true);
    const r = await act(() => api<{ done: string[]; failed: string[] }>('/skills/install', { method: 'POST', body: { scan_id: scan.id, kind: item.kind, name: item.name, account_ids: on, approved: ok } }));
    setBusy(false);
    if (!r) return;
    toast(`${item.name} is installed for ${r.done.join(', ')}`);
    if (r.failed.length) toast(r.failed.join('; '), 'error');
    onClose();
  };
  return (
    <Modal title={`Install ${item.name}`} onClose={onClose} footer={<><button className="btn" onClick={onClose}>Cancel</button><button className="btn primary" disabled={busy || !on.length || (look && !ok)} onClick={go}>{['look', 'danger'].includes(overall(item, review)) ? 'Install Anyway' : 'Install'}</button></>}>
      <div className="row"><span className="grow small mono ellipsis">{scan.source}</span><Result v={overall(item, review)} /></div>
      {(item.findings.length > 0 || review) && <Report x={item} review={review} />}
      <div className="col">{fits.map((a) => <label key={a.id} className="row"><input type="checkbox" checked={on.includes(a.id)} onChange={(e) => setOn(e.target.checked ? [...on, a.id] : on.filter((x) => x !== a.id))} /><ProviderPill provider={a.provider} />{a.label}</label>)}</div>
      {!fits.length && <p>Plugins work with Claude accounts. Add one on the Connections page first.</p>}
      <p className="small muted">{item.kind === 'plugin' ? 'The scanned copy is loaded in this app\'s threads and jobs only. It isn\'t updated by itself.' : 'The scanned copy goes into the account\'s skills folder.'}</p>
      {look && <label className="row"><input type="checkbox" checked={ok} onChange={(e) => setOk(e.target.checked)} />I read this and want to install it</label>}
    </Modal>
  );
}
