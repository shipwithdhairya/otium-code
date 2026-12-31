import { useEffect, useState } from 'react';
import { useCodex, api, post, put, del, useApi, timeAgo, ids, type AiAccount, type AtlassianAccount, type GitAccount, type Repo, type CloudAccount } from '../api';
import { More, Icon, Modal, act, toast, ProviderPill, QuotaBars, AccountStatus, FolderInput, cap } from '../components/ui';
import { useTable, TableBar, Pager, NoMatches, optionsOf, type FilterDef } from '../components/table';
import type { ReactNode } from 'react';
import { CLAUDE_MODELS } from './Chat';

/** One Connections list: search and filters appear once it has a few entries, then pages of 12. */
function ListSection<T extends { id: string }>({ title, add, rows, empty, text, filters = [], render, placeholder }: {
  title: string; add: () => void; rows: T[] | undefined; empty: string; text: (r: T) => string; filters?: FilterDef<T>[]; render: (r: T) => ReactNode; placeholder: string;
}) {
  const t = useTable(rows, { text, filters: filters.filter((f) => f.options.length > 1), pageSize: 12 });
  const n = rows?.length ?? 0;
  return (
    <section className="col" style={{ gap: 10 }}>
      <div className="row"><h2 style={{ margin: 0, fontSize: 14 }}>{title}</h2>{n > 0 && <span className="muted small">{t.active ? `${t.filtered.length} of ${n}` : n}</span>}<span className="grow" /><button className="btn sm" onClick={add}><Icon name="plus" size={13} />Add</button></div>
      {n > 0 && <TableBar compact q={t.q} total={t.all.length} setQ={t.setQ} placeholder={placeholder} filters={t.filters} values={t.values} setValue={t.setValue} active={t.active} clear={t.clear} />}
      {!!t.rows.length && <div className="grid2">{t.rows.map((r) => <div key={r.id} style={{ display: 'contents' }}>{render(r)}</div>)}</div>}
      {rows && !n && <div className="card empty small">{empty}</div>}
      {n > 0 && !t.filtered.length && <NoMatches clear={t.clear} />}
      {n > 0 && <div className="pager bare" style={{ padding: 0 }}><Pager page={t.page} size={t.size} total={t.filtered.length} shown={t.rows.length} setPage={t.setPage} /></div>}
    </section>
  );
}

// ---------- add modals (also used from the graph) ----------
export function AddAiModal({ onClose }: { onClose: () => void }) {
  const personal = !!useApi<{ personal?: boolean }>('/info').data?.personal;
  const [f, setF] = useState({ provider: 'claude', label: '', auth_mode: 'login', secret: '', model: '', use_default_home: false });
  const submit = async () => {
    const a = await act(() => post<AiAccount>('/ai-accounts', f), 'Account added');
    if (!a) return;
    if (f.auth_mode === 'login' && !f.use_default_home) await act(() => post(`/ai-accounts/${a.id}/login`), 'A terminal opened — finish signing in there');
    onClose();
  };
  return (
    <Modal title="Add AI Account" onClose={onClose} footer={<><button className="btn" onClick={onClose}>Cancel</button><button className="btn primary" disabled={!f.label || (f.auth_mode !== "login" && !f.secret)} onClick={submit}>Add</button></>}>
      <div className="form-grid">
        <label className="field">Provider<select value={f.provider} onChange={(e) => setF({ ...f, provider: e.target.value, auth_mode: 'login', secret: '' })}><option value="claude">Claude Code</option><option value="codex">Codex</option></select></label>
        <label className="field">Name<input autoFocus placeholder="e.g. Work Claude Max" value={f.label} onChange={(e) => setF({ ...f, label: e.target.value })} /></label>
        <label className="field full">Sign-In Method
          <select value={f.auth_mode} onChange={(e) => setF({ ...f, auth_mode: e.target.value })}>
            <option value="login">Subscription Login (Opens a Terminal to Sign In)</option>
            <option value="apikey">API Key (Billed per Use by the Provider)</option>
            {f.provider === 'claude' && personal && <option value="token">Long-Lived Token (From `claude setup-token`)</option>}
          </select>
        </label>
        {f.auth_mode !== 'login' && <label className="field full">{f.auth_mode === 'token' ? 'OAuth Token' : 'API Key'}<input type="password" value={f.secret} onChange={(e) => setF({ ...f, secret: e.target.value })} /></label>}
        {f.auth_mode === 'login' && <label className="check full"><input type="checkbox" checked={f.use_default_home} onChange={(e) => setF({ ...f, use_default_home: e.target.checked })} />Use the {f.provider === 'claude' ? 'Claude Code' : 'Codex'} sign-in already on this PC</label>}
      </div>
      <div className="hint">Several accounts of the same provider work side by side. Add only accounts that you are entitled to use.</div>
    </Modal>
  );
}

export function AddAtlassianModal({ onClose }: { onClose: () => void }) {
  const [f, setF] = useState({ label: '', site_url: '', email: '', token: '' });
  const submit = async () => { if (await act(() => post('/atlassian', f), 'Atlassian account added')) onClose(); };
  return (
    <Modal title="Connect Atlassian (Jira + Confluence)" onClose={onClose} footer={<><button className="btn" onClick={onClose}>Cancel</button><button className="btn primary" disabled={!f.label || !f.site_url || !f.email || !f.token} onClick={submit}>Connect</button></>}>
      <div className="form-grid">
        <label className="field">Name<input autoFocus placeholder="e.g. Acme work" value={f.label} onChange={(e) => setF({ ...f, label: e.target.value })} /></label>
        <label className="field">Site<input placeholder="your-org.atlassian.net" value={f.site_url} onChange={(e) => setF({ ...f, site_url: e.target.value })} /></label>
        <label className="field">Email<input value={f.email} onChange={(e) => setF({ ...f, email: e.target.value })} /></label>
        <label className="field">API Token<input type="password" value={f.token} onChange={(e) => setF({ ...f, token: e.target.value })} /></label>
      </div>
      <div className="hint">Create a Token at <a href="https://id.atlassian.com/manage-profile/security/api-tokens" target="_blank" rel="noreferrer">id.atlassian.com → Security → API tokens</a>. The same token works for Jira and Confluence on that site.</div>
    </Modal>
  );
}

export const PROVIDER: Record<string, string> = { bitbucket: 'Bitbucket', github: 'GitHub', gitlab: 'GitLab', generic: 'Other Git' };
const GIT_HELP: Record<string, string> = {
  bitbucket: 'Use a Bitbucket API token: Atlassian account → Security → API tokens, with repository and pull request scopes.',
  github: 'Use a fine-grained personal access token with Contents (read/write) and Pull requests (read/write).',
  gitlab: 'Use a personal access token with the api and write_repository scopes.',
  generic: 'Any https git remote. Pushes work; pull requests are not created.',
};

export function AddGitModal({ onClose }: { onClose: () => void }) {
  const [f, setF] = useState({ provider: 'bitbucket', label: '', base_url: '', api_user: '', git_user: '', token: '', author_name: '', author_email: '' });
  const submit = async () => { if (await act(() => post('/git-accounts', f), 'Git account added')) onClose(); };
  return (
    <Modal title="Add Git Account" onClose={onClose} footer={<><button className="btn" onClick={onClose}>Cancel</button><button className="btn primary" disabled={!f.label || !f.token} onClick={submit}>Add</button></>}>
      <div className="form-grid">
        <label className="field">Provider<select value={f.provider} onChange={(e) => setF({ ...f, provider: e.target.value })}><option value="bitbucket">Bitbucket Cloud</option><option value="github">GitHub</option><option value="gitlab">GitLab</option><option value="generic">Other Git (HTTPS)</option></select></label>
        <label className="field">Name<input autoFocus placeholder="e.g. Work Bitbucket" value={f.label} onChange={(e) => setF({ ...f, label: e.target.value })} /></label>
        {f.provider === 'bitbucket' && <label className="field">Atlassian Email<input value={f.api_user} onChange={(e) => setF({ ...f, api_user: e.target.value })} /></label>}
        {f.provider === 'generic' && <label className="field">Git Username<input value={f.git_user} onChange={(e) => setF({ ...f, git_user: e.target.value })} /></label>}
        <label className="field full">Token<input type="password" value={f.token} onChange={(e) => setF({ ...f, token: e.target.value })} /></label>
        <More>
        {f.provider !== 'generic' && <label className="field">Git Username<input placeholder={f.provider === 'bitbucket' ? 'x-bitbucket-api-token-auth' : f.provider === 'github' ? 'x-access-token' : f.provider === 'gitlab' ? 'oauth2' : 'username'} value={f.git_user} onChange={(e) => setF({ ...f, git_user: e.target.value })} /></label>}
        {(f.provider === 'github' || f.provider === 'gitlab') && <label className="field full">Self-Hosted URL<input placeholder={f.provider === 'github' ? 'https://github.mycorp.com' : 'https://gitlab.mycorp.com'} value={f.base_url} onChange={(e) => setF({ ...f, base_url: e.target.value })} /></label>}
        <label className="field">Commit Author Name<input value={f.author_name} onChange={(e) => setF({ ...f, author_name: e.target.value })} /></label>
        <label className="field">Commit Author Email<input value={f.author_email} onChange={(e) => setF({ ...f, author_email: e.target.value })} /></label>
        </More>
      </div>
      <div className="hint">{GIT_HELP[f.provider]}</div>
    </Modal>
  );
}

export function AddRepoModal({ onClose, gitAccounts }: { onClose: () => void; gitAccounts: GitAccount[] }) {
  const info = useApi<{ dataDir: string }>('/info');
  const [f, setF] = useState({ label: '', git_account_id: gitAccounts[0]?.id ?? '', slug: '', clone_url: '', local_path: '', base_branch: 'main' });
  const [remote, setRemote] = useState<{ slug: string; name: string; mainbranch?: string }[]>([]);
  const [pathTouched, setPathTouched] = useState(false), [named, setNamed] = useState(false);
  useEffect(() => {
    setRemote([]);
    if (f.git_account_id) api(`/git-accounts/${f.git_account_id}/repos`).then(setRemote).catch(() => {});
  }, [f.git_account_id]);
  const pick = (slug: string) => {
    const r = remote.find((x) => x.slug === slug);
    const sep = info.data?.dataDir.includes('\\') ? '\\' : '/';
    setF((x) => ({
      ...x, slug, label: named ? x.label : r?.name || slug.split('/').pop() || '', base_branch: r?.mainbranch || x.base_branch,
      local_path: pathTouched ? x.local_path : `${info.data?.dataDir ?? ''}${sep}repos${sep}${slug.replace(/\//g, sep)}`,
    }));
  };
  const submit = async () => {
    const r = await act(() => post<Repo>('/repos', f), 'Repo added');
    if (!r) return;
    await act(() => post(`/repos/${r.id}/clone`), 'Repo ready');
    onClose();
  };
  return (
    <Modal title="Add Repository" onClose={onClose} footer={<><button className="btn" onClick={onClose}>Cancel</button><button className="btn primary" disabled={!f.slug || !f.local_path} onClick={submit}>Add</button></>}>
      <div className="form-grid">
        <label className="field">Git Account<select value={f.git_account_id} onChange={(e) => setF({ ...f, git_account_id: e.target.value })}><option value="">—</option>{gitAccounts.map((g) => <option key={g.id} value={g.id}>{g.label}</option>)}</select></label>
        <label className="field">Repository
          {remote.length ? (
            <select value={f.slug} onChange={(e) => pick(e.target.value)}><option value="">Choose…</option>{remote.map((r) => <option key={r.slug} value={r.slug}>{r.slug}</option>)}</select>
          ) : <input placeholder="workspace/repo" value={f.slug} onChange={(e) => pick(e.target.value)} />}
        </label>
        <label className="field">Base Branch<input value={f.base_branch} onChange={(e) => setF({ ...f, base_branch: e.target.value })} /></label>
        {gitAccounts.find((g) => g.id === f.git_account_id)?.provider === 'generic' && <label className="field full">Clone URL (https)<input value={f.clone_url} onChange={(e) => setF({ ...f, clone_url: e.target.value })} /></label>}
        <More>
        <label className="field">Name<input value={f.label} onChange={(e) => { setNamed(!!e.target.value); setF({ ...f, label: e.target.value }); }} /></label>
        <label className="field full">Folder<FolderInput value={f.local_path} onChange={(v) => { setPathTouched(true); setF({ ...f, local_path: v }); }} />
          <span className="hint">A clone that is already there is used.</span>
        </label>
        </More>
      </div>
    </Modal>
  );
}

export function AddCloudModal({ onClose }: { onClose: () => void }) {
  const profiles = useApi<{ name: string; region: string | null; sso: boolean; role: string | null }[]>('/aws-profiles');
  const [f, setF] = useState<any>({ provider: 'aws', label: '', mode: 'profile', profile_name: '', region: '', account_ref: '', environment: '', allow_writes: false });
  const [secret, setSecret] = useState<any>({});
  const set = (k: string, v: any) => setF((x: any) => ({ ...x, [k]: v }));
  const setProvider = (p: string) => setF({ ...f, provider: p, mode: p === 'aws' ? 'profile' : p === 'gcp' ? 'adc' : 'cli' });
  const submit = async () => {
    let secret_value: any;
    if (f.provider === 'aws' && f.mode === 'keys') secret_value = secret;
    if (f.provider === 'gcp' && f.mode === 'key') { try { secret_value = { key: JSON.parse(secret.json) }; } catch { return toast('Service account key is not valid JSON', 'error'); } }
    if (f.provider === 'azure' && f.mode === 'sp') secret_value = secret;
    const c = await act(() => post<CloudAccount>('/cloud-accounts', { ...f, secret_value }), 'Cloud account added');
    if (!c) return;
    if (f.provider === 'aws') { const r = await act(() => post(`/cloud-accounts/${c.id}/test`)); if (r) toast(r.detail); }
    onClose();
  };
  return (
    <Modal title="Add Cloud Account" onClose={onClose} footer={<><button className="btn" onClick={onClose}>Cancel</button><button className="btn primary" disabled={!f.label} onClick={submit}>Add</button></>}>
      <div className="form-grid">
        <label className="field">Provider<select value={f.provider} onChange={(e) => setProvider(e.target.value)}><option value="aws">AWS</option><option value="gcp">Google Cloud</option><option value="azure">Azure</option></select></label>
        <label className="field">Name<input autoFocus placeholder="e.g. Payments prod" value={f.label} onChange={(e) => set('label', e.target.value)} /></label>
        <label className="field">Environment<input placeholder="prod, staging, dev…" value={f.environment} onChange={(e) => set('environment', e.target.value)} /></label>
        {f.provider === 'aws' && <label className="field">Credentials<select value={f.mode} onChange={(e) => set('mode', e.target.value)}><option value="profile">Existing AWS CLI Profile (SSO, Role or Keys)</option><option value="keys">Access Key</option></select></label>}
        {f.provider === 'gcp' && <label className="field">Credentials<select value={f.mode} onChange={(e) => set('mode', e.target.value)}><option value="adc">My gcloud Login</option><option value="key">Service Account Key</option></select></label>}
        {f.provider === 'azure' && <label className="field">Credentials<select value={f.mode} onChange={(e) => set('mode', e.target.value)}><option value="cli">My az Login</option><option value="sp">Service Principal</option></select></label>}
        {f.provider === 'aws' && f.mode === 'profile' && (
          <label className="field full">Profile
            <select value={f.profile_name} onChange={(e) => { const pr = profiles.data?.find((x) => x.name === e.target.value); setF({ ...f, profile_name: e.target.value, region: f.region || pr?.region || '', label: f.label || e.target.value }); }}>
              <option value="">Choose a Profile from ~/.aws…</option>
              {profiles.data?.map((pr) => <option key={pr.name} value={pr.name}>{pr.name}{pr.sso ? ' (SSO)' : pr.role ? ' (Role)' : ''}{pr.region ? ` · ${pr.region}` : ''}</option>)}
            </select>
          </label>
        )}
        {f.provider === 'aws' && f.mode === 'keys' && <>
          <label className="field">Access Key ID<input value={secret.accessKeyId ?? ''} onChange={(e) => setSecret({ ...secret, accessKeyId: e.target.value })} /></label>
          <label className="field">Secret Access Key<input type="password" value={secret.secretAccessKey ?? ''} onChange={(e) => setSecret({ ...secret, secretAccessKey: e.target.value })} /></label>
        </>}
        {f.provider === 'aws' && f.mode === 'keys' && <label className="field">Region<input placeholder="eu-west-1" value={f.region} onChange={(e) => set('region', e.target.value)} /></label>}
        {f.provider !== 'aws' && <label className="field">{f.provider === 'gcp' ? 'Project ID' : 'Subscription ID'}<input value={f.account_ref} onChange={(e) => set('account_ref', e.target.value)} /></label>}
        {f.provider === 'gcp' && f.mode === 'key' && <label className="field full">Service Account Key (JSON)<textarea rows={4} className="mono small" value={secret.json ?? ''} onChange={(e) => setSecret({ json: e.target.value })} /></label>}
        {f.provider === 'azure' && f.mode === 'sp' && <>
          <label className="field">Tenant ID<input value={secret.tenantId ?? ''} onChange={(e) => setSecret({ ...secret, tenantId: e.target.value })} /></label>
          <label className="field">Client ID<input value={secret.clientId ?? ''} onChange={(e) => setSecret({ ...secret, clientId: e.target.value })} /></label>
          <label className="field full">Client Secret<input type="password" value={secret.clientSecret ?? ''} onChange={(e) => setSecret({ ...secret, clientSecret: e.target.value })} /></label>
        </>}
        <label className="check full"><input type="checkbox" checked={f.allow_writes} onChange={(e) => set('allow_writes', e.target.checked)} />Agents May Change Resources</label>
      </div>
      <div className="hint">Off is an instruction to the agent, not a lock. For production, use credentials that can only read.</div>
    </Modal>
  );
}

const CLOUD_COLOR: Record<string, string> = { aws: '#ff9900', gcp: '#4285f4', azure: '#0078d4' };

function CloudCard({ c }: { c: CloudAccount }) {
  const [res, setRes] = useState<string | null>(null);
  return (
    <div className="card">
      <div className="card-head"><Icon name="cloud" color={CLOUD_COLOR[c.provider]} /><h2 className="grow ellipsis">{c.label}</h2>{c.environment && <span className="pill">{c.environment}</span>}<span className={`pill ${c.allow_writes ? 'warn' : 'ok'}`}>{c.allow_writes ? 'Read/Write' : 'Read-Only'}</span></div>
      <div className="card-body col">
        <div className="small muted">{c.provider.toUpperCase()} · {c.mode === 'profile' ? `profile ${c.profile_name}` : c.mode}{c.account_ref ? ` · ${c.account_ref}` : ''}{c.region ? ` · ${c.region}` : ''}</div>
        {res && <div className="ok-box">{res}</div>}
        <label className="check"><input type="checkbox" checked={!!c.allow_writes} onChange={(e) => act(() => put(`/cloud-accounts/${c.id}`, { allow_writes: e.target.checked }))} />Agents May Change Resources</label>
        <div className="row">
          <button className="btn sm" onClick={async () => { const r = await act(() => post(`/cloud-accounts/${c.id}/test`)); if (r) setRes(r.detail); }}>Test</button>
          <span className="grow" />
          <button className="btn sm ghost danger" onClick={() => confirm(`Remove ${c.label}?`) && act(() => del(`/cloud-accounts/${c.id}`))}><Icon name="trash" size={13} /></button>
        </div>
      </div>
    </div>
  );
}

export function CloudPicker({ value, clouds, onChange }: { value: string[]; clouds: CloudAccount[]; onChange: (ids: string[]) => void }) {
  return (
    <div className="row wrap" style={{ gap: 4 }}>
      {value.map((id) => { const c = clouds.find((x) => x.id === id); return <span key={id} className="pill accent">{c?.label ?? '?'}{c?.environment ? ` · ${c.environment}` : ''}<button className="btn ghost icon sm" style={{ width: 16, height: 16 }} onClick={() => onChange(value.filter((x) => x !== id))}><Icon name="x" size={10} /></button></span>; })}
      <select value="" onChange={(e) => e.target.value && onChange([...value, e.target.value])} style={{ maxWidth: 180 }}>
        <option value="">+ Cloud Account…</option>
        {clouds.filter((c) => !value.includes(c.id)).map((c) => <option key={c.id} value={c.id}>{c.label} ({c.provider}{c.environment ? ', ' + c.environment : ''})</option>)}
      </select>
    </div>
  );
}

// ---------- cards ----------
function AiCard({ a }: { a: AiAccount }) {
  const personal = !!useApi<{ personal?: boolean }>('/info').data?.personal;
  const [status, setStatus] = useState<{ loggedIn: boolean; detail: string } | null>(null);
  const [edit, setEdit] = useState(false);
  const [f, setF] = useState({ label: a.label, model: a.model ?? '', auth_mode: a.auth_mode, secret: '' });
  const codexInfo = useCodex(edit && a.provider === 'codex' ? a.id : null);
  const check = () => api(`/ai-accounts/${a.id}/status`).then(setStatus).catch((e) => setStatus({ loggedIn: false, detail: e.message }));
  useEffect(() => { void check(); }, [a.id]);
  return (
    <div className="card">
      <div className="card-head"><ProviderPill provider={a.provider} /><h2 className="grow ellipsis" title={a.home_dir}>{a.label}</h2><AccountStatus account={a} /></div>
      <div className="card-body col">
        <div className="row small">
          {status === null ? <span className="spinner" /> : status.loggedIn ? <span className="pill ok">Signed In</span> : <span className="pill err">Not Signed In</span>}
          <span className="muted ellipsis grow" title={status?.detail}>{status?.detail}</span>
          <button className="btn ghost icon sm" title="Recheck" onClick={check}><Icon name="refresh" size={12} /></button>
        </div>
        <QuotaBars account={a} />
        {edit && (
          <div className="form-grid">
            <label className="field">Name<input value={f.label} onChange={(e) => setF({ ...f, label: e.target.value })} /></label>
            <label className="field">Model<input value={f.model} list={`models-${a.id}`} placeholder="Default" onChange={(e) => setF({ ...f, model: e.target.value })} /><datalist id={`models-${a.id}`}>{(a.provider === 'codex' ? (codexInfo?.models ?? []).map((m) => m.id) : CLAUDE_MODELS).map((m) => <option key={m} value={m} />)}</datalist></label>
            <label className="field">Sign-In<select value={f.auth_mode} onChange={(e) => setF({ ...f, auth_mode: e.target.value })}><option value="login">Subscription Login</option>{a.provider === 'claude' && (personal || a.auth_mode === 'token') && <option value="token">OAuth Token</option>}<option value="apikey">API Key</option></select></label>
            {f.auth_mode !== 'login' && <label className="field">{a.has_secret ? 'Replace secret' : 'Secret'}<input type="password" value={f.secret} onChange={(e) => setF({ ...f, secret: e.target.value })} /></label>}
            <div className="full row"><button className="btn primary sm" disabled={f.auth_mode !== 'login' && !f.secret && (!a.has_secret || f.auth_mode !== a.auth_mode)} onClick={async () => { await act(() => put(`/ai-accounts/${a.id}`, { ...f, secret: f.secret || undefined }), 'Saved'); setEdit(false); void check(); }}>Save</button><button className="btn sm" onClick={() => setEdit(false)}>Cancel</button></div>
          </div>
        )}
        <div className="row wrap">
          {a.auth_mode === 'login' && <button className="btn sm" onClick={() => act(() => post(`/ai-accounts/${a.id}/login`), 'Terminal opened — sign in there, then press recheck')}><Icon name="login" size={13} />Sign In</button>}
          <button className="btn sm" onClick={() => setEdit(!edit)}>Edit</button>
          {a.limited
            ? <button className="btn sm" onClick={() => act(() => post(`/ai-accounts/${a.id}/limit`, { minutes: 0 }), 'Limit cleared')}>Clear Limit</button>
            : <button className="btn sm ghost" title="Skip this account for an hour" onClick={() => act(() => post(`/ai-accounts/${a.id}/limit`, { minutes: 60 }), 'Paused for 1h')}>Pause 1 Hour</button>}
          <span className="grow" />
          <button className="btn sm ghost danger" onClick={() => confirm(`Remove ${a.label}? (its config folder is kept on disk)`) && act(() => del(`/ai-accounts/${a.id}`))}><Icon name="trash" size={13} /></button>
        </div>
      </div>
    </div>
  );
}

function AtlassianCard({ a }: { a: AtlassianAccount }) {
  const [token, setToken] = useState('');
  return (
    <div className="card">
      <div className="card-head"><Icon name="jira" color="var(--jira)" /><h2 className="grow ellipsis">{a.label}</h2>{a.last_poll_error ? <span className="pill err">Poll Error</span> : a.account_id ? <span className="pill ok">Connected</span> : <span className="pill warn">Unverified</span>}</div>
      <div className="card-body col">
        <div className="small">{a.display_name ?? a.email} · <a href={a.site_url} target="_blank" rel="noreferrer">{a.site_url.replace('https://', '')}</a></div>
        {a.last_poll_error && <div className="error-box">{a.last_poll_error}</div>}
        <label className="check"><input type="checkbox" checked={!!a.poll_enabled} onChange={(e) => act(() => put(`/atlassian/${a.id}`, { poll_enabled: e.target.checked }))} />Watch This Account for New Work</label>
        <More title="Replace API Token"><div className="row">
          <input type="password" className="grow" placeholder="New API Token" aria-label="New API Token" value={token} onChange={(e) => setToken(e.target.value)} />
          <button className="btn sm" disabled={!token} onClick={async () => { await act(() => put(`/atlassian/${a.id}`, { token }), 'Token updated'); setToken(''); }}>Save</button>
        </div></More>
        <div className="row">
          <button className="btn sm" onClick={async () => { const r = await act(() => post(`/atlassian/${a.id}/test`)); if (r) toast(`Connected as ${r.detail}`); }}>Test</button>
          <span className="grow" />
          <button className="btn sm ghost danger" onClick={() => confirm(`Remove ${a.label}?`) && act(() => del(`/atlassian/${a.id}`))}><Icon name="trash" size={13} /></button>
        </div>
      </div>
    </div>
  );
}

function GitCard({ g }: { g: GitAccount }) {
  const [token, setToken] = useState('');
  const test = async () => { const r = await act(() => post(`/git-accounts/${g.id}/test`)); if (r) toast(r.detail); };
  // The new token is tried straight away, so a wrong one shows here and not in the middle of a ticket.
  const save = async () => { if (await act(() => put(`/git-accounts/${g.id}`, { token }), 'Token updated')) { setToken(''); await test(); } };
  return (
    <div className="card">
      <div className="card-head"><Icon name="git" color="var(--git)" /><h2 className="grow ellipsis">{g.label}</h2><span className="pill">{PROVIDER[g.provider] ?? g.provider}</span></div>
      <div className="card-body col">
        <div className="small muted">{g.api_user ? `${g.api_user}` : `Signs in as ${g.git_user}`}{g.base_url ? ` · ${g.base_url}` : ''}</div>
        {g.author_email && <div className="small muted">Commits as {g.author_name} &lt;{g.author_email}&gt;</div>}
        <More title="Replace API Token"><div className="row">
          <input type="password" className="grow" placeholder="New API Token" aria-label="New API Token" value={token} onChange={(e) => setToken(e.target.value)} />
          <button className="btn sm" disabled={!token.trim()} onClick={save}>Save</button>
        </div></More>
        <div className="row">
          <button className="btn sm" onClick={test}>Test</button>
          <span className="grow" />
          <button className="btn sm ghost danger" onClick={() => confirm(`Remove ${g.label}?`) && act(() => del(`/git-accounts/${g.id}`))}><Icon name="trash" size={13} /></button>
        </div>
      </div>
    </div>
  );
}

function RepoCard({ r, gits, clouds }: { r: Repo; gits: GitAccount[]; clouds: CloudAccount[] }) {
  const [cloning, setCloning] = useState(false);
  return (
    <div className="card">
      <div className="card-head"><Icon name="repo" /><h2 className="grow ellipsis" title={r.local_path}>{r.label}</h2>{r.cloned ? <span className="pill ok">Cloned</span> : <span className="pill warn">Not Cloned</span>}</div>
      <div className="card-body col">
        <div className="small mono">{r.slug} · {r.base_branch}</div>
        <label className="field">Git Account
          <select value={r.git_account_id ?? ''} onChange={(e) => act(() => put(`/repos/${r.id}`, { git_account_id: e.target.value || null }))}>
            <option value="">—</option>{gits.map((g) => <option key={g.id} value={g.id}>{g.label}</option>)}
          </select>
        </label>
        <div className="field"><span>Cloud Accounts</span><CloudPicker value={ids(r.cloud_ids)} clouds={clouds} onChange={(v) => act(() => put(`/repos/${r.id}/clouds`, { cloud_ids: v }))} /></div>
        <div className="row">
          {!r.cloned && <button className="btn sm" disabled={cloning} onClick={async () => { setCloning(true); await act(() => post(`/repos/${r.id}/clone`), 'Cloned'); setCloning(false); }}>{cloning ? <span className="spinner" /> : null}Clone</button>}
          <span className="grow" />
          <button className="btn sm ghost danger" onClick={() => confirm(`Remove ${r.label} from Otium Code? (files on disk are kept)`) && act(() => del(`/repos/${r.id}`))}><Icon name="trash" size={13} /></button>
        </div>
      </div>
    </div>
  );
}

export default function Connections() {
  const ai = useApi<AiAccount[]>('/ai-accounts', ['accounts']);
  const atl = useApi<AtlassianAccount[]>('/atlassian', ['accounts']);
  const git = useApi<GitAccount[]>('/git-accounts', ['accounts']);
  const repos = useApi<Repo[]>('/repos', ['accounts', 'graph']);
  const clouds = useApi<CloudAccount[]>('/cloud-accounts', ['accounts']);
  const [modal, setModal] = useState<string | null>(null);
  const prov = <T,>(get: (r: T) => string | null | undefined, rows: T[] | undefined, label = 'Providers'): FilterDef<T> =>
    ({ key: 'provider', label, options: optionsOf(rows, get, (v) => (v.length <= 3 ? v.toUpperCase() : cap(v))), match: (r, v) => get(r) === v });
  const gitName = (id: string | null) => git.data?.find((g) => g.id === id)?.label ?? '';
  return (
    <div className="page">
      <div className="page-head"><h1>Connections</h1></div>
      <div className="page-body col" style={{ gap: 28 }}>
        <ListSection title="AI Accounts" add={() => setModal('ai')} rows={ai.data} empty="Add Claude Code or Codex accounts. Add as many as you like." placeholder="Search AI Accounts"
          text={(a) => `${a.label} ${a.provider} ${a.model ?? ''} ${a.home_dir}`} render={(a) => <AiCard a={a} />}
          filters={[prov((a) => a.provider, ai.data), { key: 'state', label: 'States', options: [{ value: 'ok', label: 'Available' }, { value: 'limited', label: 'Limited' }], match: (a, v) => (v === 'limited') === a.limited }]} />
        <ListSection title="Atlassian Accounts" add={() => setModal('atl')} rows={atl.data} empty="Connect a Jira / Confluence site with an API token." placeholder="Search Atlassian Accounts"
          text={(a) => `${a.label} ${a.site_url} ${a.email} ${a.display_name ?? ''}`} render={(a) => <AtlassianCard a={a} />}
          filters={[{ key: 'poll', label: 'Polling', options: [{ value: 'on', label: 'Polling On' }, { value: 'off', label: 'Polling Off' }], match: (a, v) => (v === 'on') === !!a.poll_enabled }]} />
        <ListSection title="Git Accounts" add={() => setModal('git')} rows={git.data} empty="Add Bitbucket, GitHub, GitLab or plain git credentials." placeholder="Search Git Accounts"
          text={(g) => `${g.label} ${g.provider} ${g.git_user} ${g.api_user ?? ''} ${g.base_url ?? ''}`} render={(g) => <GitCard g={g} />}
          filters={[prov((g) => g.provider, git.data)]} />
        <ListSection title="Repositories" add={() => setModal('repo')} rows={repos.data} empty="Add the repositories agents should work in." placeholder="Search Repositories"
          text={(r) => `${r.label} ${r.slug} ${r.local_path} ${r.base_branch} ${gitName(r.git_account_id)}`} render={(r) => <RepoCard r={r} gits={git.data ?? []} clouds={clouds.data ?? []} />}
          filters={[{ key: 'git', label: 'Git Accounts', options: [...(git.data ?? []).map((g) => ({ value: g.id, label: g.label })), { value: 'none', label: 'No Git Account' }], match: (r, v) => (v === 'none' ? !r.git_account_id : r.git_account_id === v) },
            { key: 'cloned', label: 'Checkouts', options: [{ value: 'yes', label: 'Checked Out' }, { value: 'no', label: 'Not Checked Out' }], match: (r, v) => (v === 'yes') === r.cloned }]} />
        <ListSection title="Cloud Accounts" add={() => setModal('cloud')} rows={clouds.data} empty="Add the AWS / GCP / Azure accounts your projects are deployed to, then link them to repos." placeholder="Search Cloud Accounts"
          text={(c) => `${c.label} ${c.provider} ${c.profile_name ?? ''} ${c.region ?? ''} ${c.environment ?? ''} ${c.account_ref ?? ''}`} render={(c) => <CloudCard c={c} />}
          filters={[prov((c) => c.provider, clouds.data), { key: 'env', label: 'Environments', options: optionsOf(clouds.data, (c) => c.environment, cap), match: (c, v) => c.environment === v }]} />
      </div>
      {modal === 'cloud' && <AddCloudModal onClose={() => setModal(null)} />}
      {modal === 'ai' && <AddAiModal onClose={() => setModal(null)} />}
      {modal === 'atl' && <AddAtlassianModal onClose={() => setModal(null)} />}
      {modal === 'git' && <AddGitModal onClose={() => setModal(null)} />}
      {modal === 'repo' && <AddRepoModal onClose={() => setModal(null)} gitAccounts={git.data ?? []} />}
    </div>
  );
}
