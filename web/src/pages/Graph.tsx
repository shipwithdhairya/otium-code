import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  ReactFlow, useReactFlow, Background, Controls, MiniMap, Handle, Position, ConnectionMode, MarkerType,
  useNodesState, useEdgesState, type Node, type Edge, type NodeProps, type Connection,
} from '@xyflow/react';
import { useCodex, api, post, put, del, useApi, ids, type AiAccount, type AtlassianAccount, type Pipeline, type Repo, type GitAccount, type CloudAccount } from '../api';
import { More, clickable, Icon, act, providerColor, QuotaBars, AccountStatus, FolderInput } from '../components/ui';
import { useTable, TableBar, Pager, NoMatches } from '../components/table';
import { navigate } from '../App';
import { CLAUDE_MODELS, EFFORTS, EFFORT_LABEL } from './Chat';
import { modelName } from '../components/ui';
import { PROVIDER, AddAiModal, AddAtlassianModal, AddGitModal, AddRepoModal, AddCloudModal, CloudPicker } from './Connections';

const KIND_COLOR: Record<string, string> = { atlassian: 'var(--jira)', pipeline: 'var(--accent)', repo: 'var(--fg-2)', git: 'var(--git)', cloud: '#ff9900' };
const CLOUD_COLOR: Record<string, string> = { aws: '#ff9900', gcp: '#4285f4', azure: '#0078d4' };

function Shell({ kind, color, icon, children, selected, limited }: any) {
  return (
    <div className={`gnode ${selected ? 'selected' : ''} ${limited ? 'limited' : ''}`} style={{ borderTop: `3px solid ${color}` }}>
      <div className="kind" style={{ color }}><Icon name={icon} size={12} />{kind}</div>
      {children}
    </div>
  );
}

const AtlassianNode = ({ data, selected }: NodeProps) => (
  <Shell kind="Atlassian" color={KIND_COLOR.atlassian} icon="jira" selected={selected}>
    <div className="title">{data.label as string}</div>
    <div className="meta ellipsis">{data.sub as string}</div>
    <div className="meta ellipsis">{String(data.site).replace('https://', '')}</div>
    {data.error ? <div className="meta" style={{ color: 'var(--err)' }}>Poll Error</div> : !data.polling && <div className="meta">Polling Off</div>}
    <Handle type="source" position={Position.Right} id="out" />
  </Shell>
);

const PipelineNode = ({ data, selected }: NodeProps) => {
  const d = data as any;
  const watches = [d.watch_jira && 'Tickets', d.watch_jira_comments && 'Comments', d.watch_confluence && 'Confluence', d.watch_pr_comments && 'PR Reviews'].filter(Boolean);
  return (
    <Shell kind="Project" color={KIND_COLOR.pipeline} icon="rule" selected={selected}>
      <Handle type="target" position={Position.Left} id="in" />
      <div className="title">{d.label}</div>
      <div className="meta">{watches.join(' · ') || 'Watching Nothing'}</div>
      {d.jql_filter && <div className="meta mono ellipsis">{d.jql_filter}</div>}
      <div className="row" style={{ gap: 4, marginTop: 4 }}>
        {!d.enabled && <span className="pill err">Off</span>}
        <span className={`pill ${d.auto_start ? 'ok' : 'warn'}`}>{d.auto_start ? 'Auto-Start' : 'Needs Approval'}</span>
        {d.permission_mode === 'full' && <span className="pill warn">Full Access</span>}{d.permission_mode === 'auto' && <span className="pill">Auto Mode</span>}
      </div>
      <Handle type="source" position={Position.Right} id="ai" />
      <Handle type="source" position={Position.Bottom} id="repo" />
    </Shell>
  );
};

const AiNode = ({ data, selected }: NodeProps) => {
  const d = data as any;
  return (
    <Shell kind={d.provider === 'claude' ? 'Claude' : 'Codex'} color={providerColor(d.provider)} icon="bot" selected={selected} limited={d.limited}>
      <Handle type="target" position={Position.Left} id="in" />
      <div className="title">{d.label}</div>
      <div className="meta">{d.limited ? <span style={{ color: 'var(--err)' }}>{d.limited_reason}</span> : 'Available'}{d.model ? ` · ${d.model}` : ''}</div>
    </Shell>
  );
};

const RepoNode = ({ data, selected }: NodeProps) => (
  <Shell kind="Repo" color={KIND_COLOR.repo} icon="repo" selected={selected}>
    <Handle type="target" position={Position.Top} id="in" />
    <div className="title" title={data.path as string}>{data.label as string}</div>
    <div className="meta mono ellipsis">{data.slug as string}</div>
    <div className="meta">Base Branch: {data.base as string}</div>
    {(data.default as boolean) && <div className="chips"><span className="pill ok">Default</span></div>}
    {!!data.match && <div className="meta">Jira Match: {data.match as string}</div>}
    <Handle type="source" position={Position.Right} id="out" />
  </Shell>
);

const GitNode = ({ data, selected }: NodeProps) => (
  <Shell kind={PROVIDER[data.provider as string] ?? 'Git'} color={KIND_COLOR.git} icon="git" selected={selected}>
    <Handle type="target" position={Position.Left} id="in" />
    <div className="title">{data.label as string}</div>
  </Shell>
);

const CloudNode = ({ data, selected }: NodeProps) => {
  const d = data as any;
  return (
    <Shell kind={`${String(d.provider).toUpperCase()}${d.environment ? ' · ' + d.environment : ''}`} color={CLOUD_COLOR[d.provider]} icon="cloud" selected={selected}>
      <Handle type="target" position={Position.Left} id="in" />
      <div className="title">{d.label}</div>
      <div className="meta">{[d.account_ref, d.region].filter(Boolean).join(' · ')}</div>
      <div className="row" style={{ marginTop: 4 }}><span className={`pill ${d.allow_writes ? 'warn' : 'ok'}`}>{d.allow_writes ? 'Read/Write' : 'Read-Only'}</span></div>
    </Shell>
  );
};

const nodeTypes = { atlassian: AtlassianNode, pipeline: PipelineNode, ai: AiNode, repo: RepoNode, git: GitNode, cloud: CloudNode };

function styleEdge(e: Edge): Edge {
  const kind = (e.data as any)?.kind;
  const order = (e.data as any)?.order ?? 0;
  const color = kind === 'source' ? '#1868db' : kind === 'ai' ? (order === 0 ? getComputedStyle(document.documentElement).getPropertyValue('--accent').trim() : '#8a8a84') : kind === 'repo' ? '#8a8a84' : kind === 'cloud' ? '#ff9900' : '#f05033';
  return {
    ...e,
    animated: kind === 'ai' && order === 0,
    style: { stroke: color, strokeWidth: 2, strokeDasharray: kind === 'ai' && order > 0 ? '6 4' : undefined },
    markerEnd: { type: MarkerType.ArrowClosed, color },
    labelBgPadding: [6, 3],
    labelBgBorderRadius: 4,
  };
}

// ---------- project settings ----------
const OPEN = 'agentdeck.project-sections';
/** One part of the settings. Closed, it shows what is set now; which ones are open is remembered. */
function Section({ title, now, children, hint }: { title: string; now?: string; children: React.ReactNode; hint?: string }) {
  const [open, setOpen] = useState<boolean>(() => { try { return (JSON.parse(localStorage.getItem(OPEN) ?? '["Repositories"]') as string[]).includes(title); } catch { return false; } });
  const flip = (v: boolean) => {
    if (v === open) return;
    setOpen(v);
    let list: string[] = [];
    try { list = JSON.parse(localStorage.getItem(OPEN) ?? '["Repositories"]'); } catch { /* start again */ }
    localStorage.setItem(OPEN, JSON.stringify([...list.filter((x) => x !== title), ...(v ? [title] : [])]));
  };
  return (
    <details className="proj-sec" open={open} onToggle={(e) => flip(e.currentTarget.open)}>
      <summary><Icon name="right" size={12} /><h3>{title}</h3>{now && <span className="now small muted ellipsis">{now}</span>}</summary>
      <div className="body">{hint && <span className="hint">{hint}</span>}{children}</div>
    </details>
  );
}

function ProjectSettings({ rule, atl, ai, repos, gits, clouds, sharedWith, onAdd }: {
  rule: Pipeline; atl: AtlassianAccount[]; ai: AiAccount[]; repos: Repo[]; gits: GitAccount[]; clouds: CloudAccount[];
  sharedWith: { id: string; label: string }[]; onAdd: (kind: string) => void;
}) {
  const [draft, setDraft] = useState(rule);
  useEffect(() => setDraft(rule), [rule]);
  const save = (patch: Partial<Pipeline>) => act(() => put(`/pipelines/${rule.id}`, patch));
  const chain = draft.ai_chain;
  const codexAcc = ai.find((a) => a.provider === 'codex' && chain.includes(a.id));
  const codexInfo = useCodex(codexAcc?.id);
  const move = (i: number, d: number) => { const c = [...chain]; [c[i], c[i + d]] = [c[i + d], c[i]]; void save({ ai_chain: c }); };
  const toggle = (k: keyof Pipeline) => (e: React.ChangeEvent<HTMLInputElement>) => save({ [k]: e.target.checked ? 1 : 0 } as any);
  // A project can hold several repos; the first is the default a ticket starts in.
  const repoIds: string[] = draft.repo_ids?.length ? draft.repo_ids : draft.repo_id ? [draft.repo_id] : [];
  const projRepos = repoIds.map((id) => repos.find((r) => r.id === id)).filter(Boolean) as Repo[];
  const [openRepo, setOpenRepo] = useState<string | null>(null);
  const repo = projRepos.find((r) => r.id === openRepo) ?? projRepos[0];
  const saveRepo = (patch: Record<string, unknown>) => repo && act(() => put(`/repos/${repo.id}`, patch));
  const saveRepos = (list: string[]) => save({ repo_ids: list } as Partial<Pipeline>);
  const addRepo = (id: string) => { if (!repoIds.includes(id)) void saveRepos([...repoIds, id]); setOpenRepo(id); };
  const useFolder = async (path: string) => {
    if (!path.trim()) return;
    // Finds or adds the repo for that folder and adds it to this project only; other projects keep theirs.
    const r = await act(() => post<Repo>('/repos/from-folder', { path }));
    if (r) addRepo(r.id);
  };
  return (
    <>
      <div className="row"><Icon name="rule" color="var(--accent)" /><b className="grow">Project Settings</b><label className="check"><input type="checkbox" checked={!!draft.enabled} onChange={toggle('enabled')} />Enabled</label></div>
      <label className="field">Name<input value={draft.label} onChange={(e) => setDraft({ ...draft, label: e.target.value })} onBlur={() => draft.label.trim() && save({ label: draft.label })} /></label>

      <Section title="Repositories" now={projRepos.map((r) => r.label).join(', ') || 'None'} hint="A ticket starts in the default repo, or in one whose Jira match fits it. The agent adds others when the work needs them, and each gets its own pull request.">
        {projRepos.map((r, i) => (
          <div key={r.id} className={`repo-row card${repo?.id === r.id ? ' sel' : ''}`} {...clickable(() => setOpenRepo(r.id))}>
            <div className="row">
              <b className="grow ellipsis" title={r.local_path}>{r.label}</b>
              {i === 0 ? <span className="pill ok">Default</span> : <button className="btn ghost sm" onClick={(e) => { e.stopPropagation(); void saveRepos([r.id, ...repoIds.filter((x) => x !== r.id)]); }}>Make Default</button>}
              <button className="btn ghost icon sm" aria-label={`Remove ${r.label}`} title="Remove From Project" onClick={(e) => { e.stopPropagation(); void saveRepos(repoIds.filter((x) => x !== r.id)); }}><Icon name="x" size={12} /></button>
            </div>
            {!r.cloned && <div className="small muted">Not Checked Out</div>}
          </div>
        ))}
        {!projRepos.length && <div className="small muted">Choose a folder with a git checkout, or pick a repo you added before.</div>}
        {!!sharedWith.length && <div className="warn-box small">Repos here are also used by {sharedWith.map((x) => x.label).join(', ')}.</div>}
        <FolderInput key={'add' + projRepos.length} value="" placeholder="Add a Repo Folder" onCommit={useFolder} />
        {repos.some((r) => !repoIds.includes(r.id)) && (
          <select value="" onChange={(e) => e.target.value && addRepo(e.target.value)}>
            <option value="">Add a Repo You Added…</option>{repos.filter((r) => !repoIds.includes(r.id)).map((r) => <option key={r.id} value={r.id}>{r.label} · {r.local_path}</option>)}
          </select>
        )}
        <button className="btn sm ghost" style={{ alignSelf: 'flex-start' }} onClick={() => onAdd('repo')}><Icon name="plus" size={12} />Clone a New Repo</button>
      </Section>

      {repo && (
        <Section title="Repository Settings" now={repo.label}>
          <b className="small">{repo.label}</b>
          <label className="field">Base Branch<input className="mono small" defaultValue={repo.base_branch} key={repo.id + repo.base_branch} onBlur={(e) => e.target.value.trim() && e.target.value !== repo.base_branch && saveRepo({ base_branch: e.target.value.trim() })} />
            <span className="hint">New ticket branches start here unless you pick another branch for a ticket in the Planner.</span></label>
          {projRepos.length > 1 && (
            <label className="field">Jira Match<input className="mono small" placeholder="e.g. gui, frontend" defaultValue={repo.jira_match ?? ''} key={repo.id + 'm' + (repo.jira_match ?? '')} onBlur={(e) => e.target.value !== (repo.jira_match ?? '') && saveRepo({ jira_match: e.target.value.trim() || null })} />
              <span className="hint">Comma-separated components, labels or words in the summary. A ticket that matches starts in this repo.</span></label>
          )}
          <label className="field">Git Account
            <select value={repo.git_account_id ?? ''} onChange={(e) => saveRepo({ git_account_id: e.target.value || null })}>
              <option value="">None (Can't Open Pull Requests)</option>{gits.map((g) => <option key={g.id} value={g.id}>{g.label}</option>)}
            </select>
          </label>
          <button className="btn sm ghost" style={{ alignSelf: 'flex-start' }} onClick={() => onAdd('git')}><Icon name="plus" size={12} />Add a Git Account</button>
          <div className="field"><span>Cloud Accounts</span><CloudPicker value={ids(repo.cloud_ids)} clouds={clouds} onChange={(v) => act(() => put(`/repos/${repo.id}/clouds`, { cloud_ids: v }))} /></div>
          <button className="btn sm ghost" style={{ alignSelf: 'flex-start' }} onClick={() => onAdd('cloud')}><Icon name="plus" size={12} />Add a Cloud Account</button>
        </Section>
      )}

      <Section title="Where Work Comes From" now={atl.find((a) => a.id === draft.atlassian_account_id)?.label ?? 'No Atlassian Account'}>
        <label className="field">Atlassian Account
          <select value={draft.atlassian_account_id ?? ''} onChange={(e) => save({ atlassian_account_id: e.target.value || null })}>
            <option value="">None</option>{atl.map((a) => <option key={a.id} value={a.id}>{a.label}</option>)}
          </select>
        </label>
        <button className="btn sm ghost" style={{ alignSelf: 'flex-start' }} onClick={() => onAdd('atl')}><Icon name="plus" size={12} />Add an Atlassian Account</button>
        <div className="col" style={{ gap: 4 }}>
          <span className="small dim">Watch For</span>
          <label className="check"><input type="checkbox" checked={!!draft.watch_jira} onChange={toggle('watch_jira')} />New Jira Tickets Assigned to Me</label>
          <label className="check"><input type="checkbox" checked={!!draft.watch_jira_comments} onChange={toggle('watch_jira_comments')} />New Comments on Tickets It Worked On</label>
          <label className="check"><input type="checkbox" checked={!!draft.watch_confluence} onChange={toggle('watch_confluence')} />Confluence Tasks Assigned to Me</label>
          <label className="check"><input type="checkbox" checked={!!draft.watch_pr_comments} onChange={toggle('watch_pr_comments')} />Review Comments on Its Pull Requests</label>
        </div>
        <label className="field">Only Tickets Matching (Extra JQL)
          <input className="mono small" placeholder='e.g. project = PAY AND labels = agent' value={draft.jql_filter ?? ''} onChange={(e) => setDraft({ ...draft, jql_filter: e.target.value })} onBlur={() => save({ jql_filter: draft.jql_filter })} />
          <span className="hint">Added to "assigned to me and not Done". Use it to tie one Jira project to this project.</span>
        </label>
      </Section>

      <Section title="AI Accounts" now={chain.map((id) => ai.find((a) => a.id === id)?.label ?? 'Missing').join(', ') || 'None'} hint="Tried in order. The next one takes over when one is out of usage.">
        {chain.map((id, i) => {
          const a = ai.find((x) => x.id === id);
          return (
            <div key={id} className="row card" style={{ padding: '4px 6px' }}>
              <span className="mono small muted" style={{ width: 16 }}>{i + 1}</span>
              <span className="dotc" style={{ background: providerColor(a?.provider ?? '') }} />
              <span className="grow ellipsis">{a?.label ?? 'Missing'}</span>
              {a?.limited && <span className="pill err">Limited</span>}
              <button className="btn ghost icon sm" aria-label="Move up" disabled={i === 0} onClick={() => move(i, -1)}><Icon name="up" size={12} /></button>
              <button className="btn ghost icon sm" aria-label="Move down" disabled={i === chain.length - 1} onClick={() => move(i, 1)}><Icon name="down" size={12} /></button>
              <button className="btn ghost icon sm" aria-label="Remove" onClick={() => save({ ai_chain: chain.filter((x) => x !== id) })}><Icon name="x" size={12} /></button>
            </div>
          );
        })}
        {chain.length > 1 && <div className="hint">The providers' terms don't clearly allow moving between subscriptions to get past a limit, so use accounts meant for this work, or an API key as the fallback.</div>}
        <select value="" onChange={(e) => e.target.value && save({ ai_chain: [...chain, e.target.value] })}>
          <option value="">+ Add AI Account…</option>
          {ai.filter((a) => !chain.includes(a.id)).map((a) => <option key={a.id} value={a.id}>{a.label} ({a.provider})</option>)}
        </select>
        <button className="btn sm ghost" style={{ alignSelf: 'flex-start' }} onClick={() => onAdd('ai')}><Icon name="plus" size={12} />Sign In a New AI Account</button>
      </Section>

      <Section title="Default Model" now={draft.model ? modelName(draft.model) : 'Account Default'} hint="For new threads. You can change it in a thread at any time.">
        <label className="field">Claude Model
          <select value={draft.model ?? ''} onChange={(e) => save({ model: e.target.value || null })}>
            <option value="">Account Default{(() => { const a = ai.find((x) => x.id === chain.find((c) => ai.find((y) => y.id === c)?.provider === 'claude')); return a?.model ? ` (${modelName(a.model)})` : ''; })()}</option>
            {CLAUDE_MODELS.map((m) => <option key={m} value={m}>{modelName(m)}</option>)}
            {draft.model && !CLAUDE_MODELS.includes(draft.model) && <option value={draft.model}>{modelName(draft.model)}</option>}
          </select>
        </label>
        {(codexAcc || draft.codex_model) && <label className="field">Codex Model
          <select value={draft.codex_model ?? ''} onChange={(e) => save({ codex_model: e.target.value || null })}>
            <option value="">Account Default{codexAcc?.model ? ` (${modelName(codexAcc.model)})` : ''}</option>
            {(codexInfo?.models ?? []).map((m) => <option key={m.id} value={m.id}>{modelName(m.id)}</option>)}
            {draft.codex_model && !codexInfo?.models.some((m) => m.id === draft.codex_model) && <option value={draft.codex_model}>{modelName(draft.codex_model)}</option>}
          </select>
          {codexAcc && codexInfo && !codexInfo.models.length && <span className="hint">Codex couldn't list its models. Check that it is installed and signed in.</span>}
        </label>}
        <label className="field">Effort
          <select value={draft.effort ?? ''} onChange={(e) => save({ effort: e.target.value || null })}>
            <option value="">Default</option>{EFFORTS.map((x) => <option key={x} value={x}>{EFFORT_LABEL[x]}</option>)}
          </select>
        </label>
      </Section>

      <Section title="How the Agent Works" now={draft.auto_start ? 'Starts Automatically' : 'Waits for Approval'}>
        <label className="check"><input type="checkbox" checked={!!draft.auto_start} onChange={toggle('auto_start')} />Start Automatically (Otherwise Waits for Approval in the Planner)</label>
        <label className="check"><input type="checkbox" checked={!!draft.review_first} onChange={toggle('review_first')} />Let Me Review Changes Before They Are Pushed</label>
        <label className="check"><input type="checkbox" checked={!!draft.fix_builds} onChange={toggle('fix_builds')} />Fix Failed Builds of Its Pull Requests (Up to 2 Tries)</label>
        <label className="check"><input type="checkbox" checked={!!draft.atl_write} onChange={toggle('atl_write')} />Let the Agent Change Jira and Confluence</label>
        <label className="field">Second Opinion
          <select value={draft.check_ai ?? 'off'} onChange={(e) => save({ check_ai: e.target.value })}>
            <option value="off">Off</option><option value="auto">Automatic (Another AI of This Project if There Is One)</option>
            {ai.filter((a) => chain.includes(a.id) || a.id === draft.check_ai).map((a) => <option key={a.id} value={a.id}>{a.label}</option>)}
          </select>
          <span className="hint">A second AI reads the changes before they are pushed. It can only read files. What must be fixed goes back to the agent once. Uses extra usage.</span>
        </label>
        <label className="field">Permissions
          <select value={draft.permission_mode} onChange={(e) => save({ permission_mode: e.target.value as any })}>
            <option value="edits">Edit Files Only</option>
            <option value="auto">Auto (Runs Commands, Except Destructive Ones)</option>
            <option value="full">Full Access (No Checks)</option>
          </select>
        </label>
        <label className="field">Extra Instructions
          <textarea rows={4} value={draft.instructions ?? ''} placeholder="e.g. Run `npm test` before finishing. Follow CONTRIBUTING.md." onChange={(e) => setDraft({ ...draft, instructions: e.target.value })} onBlur={() => save({ instructions: draft.instructions })} />
        </label>
        <More>
        <label className="field">Jira Status After Pushing
          <input value={draft.review_status ?? ''} placeholder="In Review" onChange={(e) => setDraft({ ...draft, review_status: e.target.value })} onBlur={() => save({ review_status: draft.review_status || null })} />
          <span className="hint">The name of the status in your Jira. Enter none to leave tickets where they are.</span>
        </label>
        <label className="field">Branch Name
          <input className="mono small" value={draft.branch_template ?? ''} placeholder="feature/{key}-{title}" onChange={(e) => setDraft({ ...draft, branch_template: e.target.value })} onBlur={() => save({ branch_template: draft.branch_template || null })} />
          <span className="hint">For new tickets. Needs {'{key}'}; {'{title}'} is optional.</span>
        </label>
        </More>
      </Section>

      <button className="btn danger" style={{ alignSelf: 'flex-start' }} onClick={async () => { if (confirm(`Delete the project "${rule.label}"? Its accounts, repo and folder are kept.`)) { await act(() => del(`/pipelines/${rule.id}`)); navigate('graph'); } }}><Icon name="trash" size={13} />Delete Project</button>
    </>
  );
}

function NodeCard({ node, ai, onClose }: { node: Node; ai: AiAccount[]; onClose: () => void }) {
  const d = node.data as any;
  const acc = node.type === 'ai' ? ai.find((a) => a.id === node.id) : undefined;
  return (
    <div className="card card-body col" style={{ gap: 8 }}>
      <div className="row"><b className="grow ellipsis">{d.label}</b><button className="btn ghost icon sm" aria-label="Close" onClick={onClose}><Icon name="x" size={12} /></button></div>
      {acc && <><AccountStatus account={acc} /><QuotaBars account={acc} />{acc.limited && <button className="btn sm" onClick={() => act(() => post(`/ai-accounts/${acc.id}/limit`, { minutes: 0 }), 'Limit cleared')}>Clear Limit</button>}</>}
      {node.type === 'repo' && <span className="small mono muted" style={{ wordBreak: 'break-all' }}>{d.path}</span>}
      {node.type !== 'pipeline' && <a className="btn sm" href="#/connections">Manage in Connections</a>}
    </div>
  );
}

const LIST = 'agentdeck.projects';
/** Fits the graph into its new width once the project list was folded or shown. */
function Refit({ folded }: { folded: boolean }) {
  const { fitView } = useReactFlow();
  const here = useRef<HTMLSpanElement>(null);
  const now = useRef(folded);
  const fitted = useRef(folded);
  now.current = folded;
  useEffect(() => {
    const seen = new ResizeObserver(() => {
      if (fitted.current === now.current) return;
      fitted.current = now.current;
      requestAnimationFrame(() => void fitView({ padding: 0.25 })); // the graph has taken over its new size by then
    });
    seen.observe(here.current!.closest('.react-flow')!);
    return () => seen.disconnect();
  }, []);
  return <span ref={here} hidden />;
}
export default function Graph({ arg }: { arg?: string }) {
  const rules = useApi<Pipeline[]>('/pipelines', ['graph']);
  const ai = useApi<AiAccount[]>('/ai-accounts', ['accounts']);
  const atl = useApi<AtlassianAccount[]>('/atlassian', ['accounts']);
  const repos = useApi<Repo[]>('/repos', ['accounts', 'graph']);
  const git = useApi<GitAccount[]>('/git-accounts', ['accounts']);
  const clouds = useApi<CloudAccount[]>('/cloud-accounts', ['accounts']);
  const pid = arg && rules.data?.some((r) => r.id === arg) ? arg : rules.data?.[0]?.id;
  const graph = useApi<{ nodes: Node[]; edges: Edge[]; sharedRepoWith: { id: string; label: string }[] }>(pid ? `/projects/${pid}/graph` : null, ['graph', 'accounts']);
  const [nodes, setNodes, onNodesChange] = useNodesState<Node>([]);
  const [edges, setEdges, onEdgesChange] = useEdgesState<Edge>([]);
  const [picked, setPicked] = useState<string | null>(null);
  const [modal, setModal] = useState<string | null>(null);
  const [folded, setFolded] = useState(localStorage.getItem(LIST) === 'folded');
  const fold = () => {
    localStorage.setItem(LIST, folded ? 'open' : 'folded');
    setFolded(!folded);
  };
  const atlName = (id: string | null) => atl.data?.find((a) => a.id === id)?.label ?? '';
  const repoOf = (r: Pipeline) => repos.data?.find((x) => x.id === r.repo_id);
  const list = useTable(rules.data, { text: (r) => `${r.label} ${atlName(r.atlassian_account_id)} ${repoOf(r)?.label ?? ''} ${repoOf(r)?.local_path ?? ''} ${r.jql_filter ?? ''}`, pageSize: 15, filters: [
    { key: 'state', label: 'States', options: [{ value: 'on', label: 'Enabled' }, { value: 'off', label: 'Off' }], match: (r, v) => (v === 'on') === !!r.enabled },
    { key: 'atl', label: 'Sources', options: (atl.data ?? []).map((a) => ({ value: a.id, label: a.label })), match: (r, v) => r.atlassian_account_id === v },
  ] });

  useEffect(() => { if (!arg && pid) history.replaceState(null, '', `#/graph/${pid}`); }, [arg, pid]);
  useEffect(() => setPicked(null), [pid]);
  useEffect(() => {
    if (!graph.data) return;
    setNodes(graph.data.nodes.map((n) => ({ ...n, deletable: false })));
    setEdges(graph.data.edges.map(styleEdge));
  }, [graph.data]);

  const onConnect = useCallback((c: Connection) => { void act(() => post('/graph/connect', { source: c.source, target: c.target })); }, []);
  const onEdgesDelete = useCallback((es: Edge[]) => { es.forEach((e) => void act(() => post('/graph/disconnect', { source: e.source, target: e.target }))); }, []);
  const onNodeDragStop = useCallback((_: any, _n: Node, dragged: Node[]) => {
    if (pid) void put('/graph/layout', { positions: dragged.map((n) => ({ id: `${pid}:${n.id}`, x: n.position.x, y: n.position.y })) });
  }, [pid]);

  const addProject = async () => {
    const r = await act(() => post<Pipeline>('/pipelines', { label: `Project ${(rules.data?.length ?? 0) + 1}`, ai_chain: ai.data?.filter((a) => !a.limited).slice(0, 1).map((a) => a.id) ?? [], auto_start: false }));
    if (r) navigate('graph', r.id);
  };
  const rule = rules.data?.find((r) => r.id === pid);
  const node = graph.data?.nodes.find((n) => n.id === picked && n.id !== pid);

  return (
    <div className="page">
      <div className="page-head">
        <button className="btn ghost icon" title={folded ? 'Show Project List' : 'Hide Project List'} aria-label={folded ? 'Show Project List' : 'Hide Project List'} aria-expanded={!folded} onClick={fold}><Icon name={folded ? 'right' : 'left'} size={16} /></button>
        <h1>Projects</h1>
        {folded && !!pid && <select aria-label="Project" value={pid} onChange={(e) => navigate('graph', e.target.value)}>{rules.data?.map((r) => <option key={r.id} value={r.id}>{r.label}</option>)}</select>}
        <span className="grow" />
        <button className="btn primary" onClick={addProject}><Icon name="plus" size={14} />New Project</button>
      </div>
      <div className={`projects-wrap${folded ? ' folded' : ''}`}>
        {!folded && <aside className="proj-list">
          <TableBar compact q={list.q} total={list.all.length} setQ={list.setQ} placeholder="Search Projects" filters={list.filters} values={list.values} setValue={list.setValue} active={list.active} clear={list.clear} />
          <div className="col" style={{ gap: 4, overflow: 'auto', flex: 1, minHeight: 0 }}>
            {list.rows.map((r) => {
              const rp = repoOf(r);
              return (
                <button key={r.id} className={`proj-item ${r.id === pid ? 'active' : ''}`} onClick={() => navigate('graph', r.id)}>
                  <span className="row" style={{ gap: 6 }}><b className="grow ellipsis">{r.label}</b>{!r.enabled && <span className="pill err">Off</span>}</span>
                  <span className="small muted ellipsis">{atlName(r.atlassian_account_id) || 'No Source'} · {r.ai_chain.length} AI</span>
                  <span className="small muted ellipsis" title={rp?.local_path}>{rp?.label ?? 'No Repository'}</span>
                </button>
              );
            })}
            {rules.data && !rules.data.length && <div className="empty small">No projects yet. Press New Project.</div>}
            {!!rules.data?.length && !list.filtered.length && <NoMatches clear={list.clear} />}
          </div>
          <Pager page={list.page} size={list.size} total={list.filtered.length} shown={list.rows.length} setPage={list.setPage} />
        </aside>}
        <div style={{ position: 'relative', minHeight: 0 }}>
          {rule ? (
            <ReactFlow key={pid}
              nodes={nodes} edges={edges} nodeTypes={nodeTypes} forceColorMode="light" connectionMode={ConnectionMode.Loose}
              onNodesChange={onNodesChange} onEdgesChange={onEdgesChange} onConnect={onConnect} onEdgesDelete={onEdgesDelete}
              onNodeDragStop={onNodeDragStop} onNodeClick={(_, n) => setPicked(n.id)} onPaneClick={() => setPicked(null)}
              minZoom={0.3} fitView fitViewOptions={{ padding: 0.25 }} proOptions={{ hideAttribution: true }} deleteKeyCode={['Backspace', 'Delete']}
            >
              <Background gap={22} color="var(--line-2)" />
              <Controls />
              <Refit folded={folded} />
            </ReactFlow>
          ) : <div className="empty" style={{ position: 'absolute', inset: 0, display: 'grid', placeItems: 'center' }}>{rules.data ? 'Create a project to see its graph.' : <span className="spinner" />}</div>}
        </div>
        <aside className="inspector">
          {node && <NodeCard node={node} ai={ai.data ?? []} onClose={() => setPicked(null)} />}
          {rule && atl.data && ai.data && repos.data && git.data && clouds.data &&
            <ProjectSettings rule={rule} atl={atl.data} ai={ai.data} repos={repos.data} gits={git.data} clouds={clouds.data} sharedWith={graph.data?.sharedRepoWith ?? []} onAdd={setModal} />}
        </aside>
      </div>
      {modal === 'ai' && <AddAiModal onClose={() => setModal(null)} />}
      {modal === 'atl' && <AddAtlassianModal onClose={() => setModal(null)} />}
      {modal === 'git' && <AddGitModal onClose={() => setModal(null)} />}
      {modal === 'cloud' && <AddCloudModal onClose={() => setModal(null)} />}
      {modal === 'repo' && <AddRepoModal onClose={() => setModal(null)} gitAccounts={git.data ?? []} />}
    </div>
  );
}
