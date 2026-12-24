import { useState, type ReactNode } from 'react';
import { put, post, useApi, type AiAccount, type AtlassianAccount, type GitAccount, type Pipeline, type Repo } from '../api';
import { Icon, act } from '../components/ui';
import { navigate } from '../App';
import { AddAiModal, AddAtlassianModal, AddGitModal, AddRepoModal } from './Connections';

type Tools = { git: string | null; gitOk: boolean; claude: string | null; codex: string | null; secretsLost: boolean };

function Step({ n, done, title, children }: { n: number; done: boolean; title: string; children: ReactNode }) {
  return <div className="card card-body setup-step"><span className={`setup-no ${done ? 'done' : ''}`} aria-label={done ? 'Done' : `Step ${n}`}>{done ? <Icon name="check" size={13} /> : n}</span><div className="col grow" style={{ gap: 8 }}><b>{title}</b>{children}</div></div>;
}

/** First-time setup: what has to be on the PC, then accounts, a repository and a project. */
export default function Setup() {
  const tools = useApi<Tools>('/setup');
  const ai = useApi<AiAccount[]>('/ai-accounts', ['accounts']).data ?? [];
  const atl = useApi<AtlassianAccount[]>('/atlassian', ['accounts']).data ?? [];
  const git = useApi<GitAccount[]>('/git-accounts', ['accounts']).data ?? [];
  const repos = useApi<Repo[]>('/repos', ['graph', 'accounts']).data ?? [];
  const projects = useApi<Pipeline[]>('/pipelines', ['graph']).data ?? [];
  const [add, setAdd] = useState<'ai' | 'atl' | 'git' | 'repo' | null>(null);
  const [name, setName] = useState('');
  const t = tools.data;
  const finish = async (page: string, arg?: string) => { await act(() => put('/settings', { setup_done: '1' })); navigate(page, arg); };
  const create = async () => {
    const p = await act(() => post<Pipeline>('/pipelines', { label: name.trim(), atlassian_account_id: atl[0]?.id ?? null, repo_id: repos[0]?.id ?? null, ai_chain: ai.slice(0, 1).map((a) => a.id), auto_start: false, permission_mode: 'auto' }));
    if (p && await act(() => put(`/pipelines/${p.id}`, { review_first: true, repo_ids: repos.map((r) => r.id) }))) await finish('graph', p.id);
  };
  const tool = (ok: boolean, label: string, version: string | null | undefined, help: ReactNode) => (
    <div className="row"><span style={{ color: ok ? 'var(--ok)' : 'var(--fg-3)', display: 'flex' }}><Icon name={ok ? 'check' : 'x'} size={14} /></span><span>{label}</span><span className="small muted">{ok ? version : help}</span></div>
  );
  const have = (names: string[]) => names.length > 0 && <div className="small muted">{names.join(', ')}</div>;
  return (
    <div className="page">
      <div className="page-head"><h1>Set Up Otium Code</h1><span className="grow" /><button className="btn ghost" onClick={() => finish('planner')}>{projects.length ? 'Done' : 'Skip for Now'}</button></div>
      <div className="page-body"><div className="col" style={{ gap: 12, maxWidth: 760 }}>
        {t?.secretsLost && <div className="warn-box row"><span className="grow">The saved tokens can't be read on this PC or Windows account. Remove the accounts under Connections and add them again.</span><button className="btn sm" onClick={async () => { await act(() => put('/settings', { secrets_lost: '' })); void tools.reload(); }}>Got It</button></div>}
        <Step n={1} done={!!t?.gitOk && !!(t.claude || t.codex)} title="Programs on This PC">
          {!t ? <span className="spinner" /> : <>
            {tool(t.gitOk, 'Git', t.git, <>{t.git ? `${t.git} is too old. ` : ''}Install version 2.40 or newer from <a href="https://git-scm.com/download/win" target="_blank" rel="noreferrer">git-scm.com</a></>)}
            {tool(!!t.claude, 'Claude Code', t.claude, <>Follow <a href="https://code.claude.com/docs/en/setup" target="_blank" rel="noreferrer">Anthropic's instructions</a>. Needed only for Claude accounts.</>)}
            {tool(!!t.codex, 'Codex', t.codex, <>Run <code>npm i -g @openai/codex</code>. Needed only for Codex accounts.</>)}
            <button className="btn sm" style={{ alignSelf: 'flex-start' }} disabled={tools.loading} onClick={() => tools.reload()}>{tools.loading && <span className="spinner" />}Check Again</button></>}
        </Step>
        <Step n={2} done={ai.length > 0} title="AI Account">{!ai.length && <div className="small muted">Your own Claude or ChatGPT subscription, or an API key. You sign in with the provider's own program.</div>}{have(ai.map((a) => a.label))}<button className="btn sm" style={{ alignSelf: 'flex-start' }} onClick={() => setAdd('ai')}><Icon name="plus" size={12} />Add AI Account</button></Step>
        <Step n={3} done={atl.length > 0} title="Jira and Confluence">{!atl.length && <div className="small muted">Where tickets come from.</div>}{have(atl.map((a) => a.label))}<button className="btn sm" style={{ alignSelf: 'flex-start' }} onClick={() => setAdd('atl')}><Icon name="plus" size={12} />Connect Atlassian</button></Step>
        <Step n={4} done={git.length > 0 && repos.length > 0} title="Git Account and Repositories">{!(git.length && repos.length) && <div className="small muted">Where the code is and where pull requests are opened. Add every repository the project uses.</div>}{have([...git.map((a) => a.label), ...repos.map((r) => r.label)])}
          <div className="row"><button className="btn sm" onClick={() => setAdd('git')}><Icon name="plus" size={12} />Add Git Account</button><button className="btn sm" onClick={() => setAdd('repo')}><Icon name="plus" size={12} />Add Repository</button></div></Step>
        <Step n={5} done={projects.length > 0} title="Project">
          {projects.length ? have(projects.map((p) => p.label)) : <><div className="small muted">Connects the pieces above. It starts carefully: tickets wait for your approval, and so do changes before they are pushed. You can change both in the project.</div>
            <form className="row" onSubmit={(e) => { e.preventDefault(); if (name.trim() && ai.length && repos.length) void create(); }}><input className="grow" aria-label="Project Name" placeholder="Project Name" value={name} onChange={(e) => setName(e.target.value)} /><button className="btn primary" disabled={!name.trim() || !ai.length || !repos.length} title={!ai.length || !repos.length ? 'Add an AI account and a repository first' : undefined}>Create Project</button></form></>}
        </Step>
      </div></div>
      {add === 'ai' && <AddAiModal onClose={() => setAdd(null)} />}
      {add === 'atl' && <AddAtlassianModal onClose={() => setAdd(null)} />}
      {add === 'git' && <AddGitModal onClose={() => setAdd(null)} />}
      {add === 'repo' && <AddRepoModal gitAccounts={git} onClose={() => setAdd(null)} />}
    </div>
  );
}
