import { useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { useCodex, api, post, put, del, useApi, useEvents, timeAgo, ids, type AiAccount, type Message, type Thread, type CloudAccount, type Job } from '../api';
import { CloudPicker } from './Connections';
import { clickable, Icon, act, providerColor, FolderInput, usageName, cap, modelName } from '../components/ui';
import { Markdown } from '../components/markdown';
import { navigate } from '../App';
import { MAX_PANES, focused, shown } from '../panes';
import { useTable, TableBar, Pager, NoMatches } from '../components/table';

/** A bare family name lets Claude pick the version; the full ids pin one. */
export const CLAUDE_MODELS = ['fable', 'claude-fable-5-2', 'opus', 'claude-opus-5-6', 'claude-opus-5-5', 'sonnet', 'claude-sonnet-5-6', 'claude-sonnet-5-5', 'haiku', 'claude-haiku-5-5'];
export const EFFORTS = ['low', 'medium', 'high', 'xhigh', 'max'];
export const EFFORT_LABEL: Record<string, string> = { low: 'Low', medium: 'Medium', high: 'High', xhigh: 'Extra High', max: 'Max' };
const MODE_LABEL: Record<string, string> = { edits: 'Edit Files', auto: 'Auto', full: 'Full Access' };
/** Commands Otium Code handles itself (interactive-only in the CLI). Everything else is sent to the agent as typed. */
const LOCAL: { name: string; hint: string; args?: boolean }[] = [
  { name: 'model', hint: 'Choose this thread\'s model', args: true },
  { name: 'effort', hint: 'Choose reasoning effort', args: true },
  { name: 'mode', hint: 'Choose what the agent may do: Edit Files, Auto or Full Access', args: true },
  { name: 'usage', hint: 'Show live usage for this thread\'s account' },
  { name: 'status', hint: 'Show this thread\'s account, model, folder and mode' },
  { name: 'clear', hint: 'Start a fresh conversation (history stays visible)' },
  { name: 'new', hint: 'Same as /clear' },
  { name: 'help', hint: 'List available commands' },
];
/** Usage windows of an account. A window whose reset time has passed counts as 0%. */
function UsageBars({ acc }: { acc: AiAccount }) {
  const quota = Object.entries(acc.quota ?? {}).sort(([a], [b]) => a.localeCompare(b));
  if (!quota.length) return <span className="small muted">{acc.provider === 'claude' ? 'Checking usage…' : 'Usage shows after the first run'}</span>;
  return (
    <div className="col" style={{ gap: 8 }}>
      {quota.map(([k, w]) => {
        const reset = !!w.resetsAt && w.resetsAt <= Date.now();
        const pct = reset ? 0 : Math.round(w.utilization * 100);
        return (
          <div key={k} className="col" style={{ gap: 4 }}>
            <div className="usage-row"><span>{usageName(k)}</span><span>{pct}%</span></div>
            <div className="usage-bar"><div style={{ width: `${Math.min(100, pct)}%`, background: pct >= 90 ? 'var(--err)' : pct >= 70 ? 'var(--warn)' : undefined }} /></div>
            {w.resetsAt && !reset && <span className="small muted">Resets {new Date(w.resetsAt).toLocaleString([], { weekday: 'short', hour: '2-digit', minute: '2-digit' })}</span>}
          </div>
        );
      })}
      {acc.quota_at && <span className="small muted">Checked {timeAgo(acc.quota_at)}</span>}
    </div>
  );
}
type Card = { id: number; title: string; lines?: string[]; usage?: AiAccount };

const ISSUE = /^([A-Z][A-Z0-9]+-\d+):?\s*(.*)$/;
const splitKey = (title: string) => { const m = ISSUE.exec(title); return m ? { key: m[1], rest: m[2] || title } : { key: null, rest: title }; };
const clock = (ms: number) => new Date(ms).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });

/** C:\Users\me\repo\lib\upload\run.py → …\lib\upload\run.py (the full path stays in the expanded row). */
const shortPath = (p: string) => {
  if (!/^([A-Za-z]:[\\/]|\/)/.test(p)) return p;
  const sep = p.includes('\\') ? '\\' : '/';
  const parts = p.split(/[\\/]/).filter(Boolean);
  return parts.length > 4 ? '…' + sep + parts.slice(-3).join(sep) : p;
};
function toolSummary(input: any): string {
  if (!input) return '';
  if (typeof input === 'string') return input;
  if (Array.isArray(input)) return input.map((c) => (c?.path ? shortPath(c.path) : '')).filter(Boolean).join(', ');
  const file = input.file_path ?? input.notebook_path ?? (input.command ? undefined : input.path);
  if (file) return shortPath(String(file)) + (input.pattern ? `  ${input.pattern}` : '');
  return input.command ?? input.pattern ?? input.query ?? input.jql ?? input.cql ?? input.issue_key ?? input.key ?? (input.ticket && [input.ticket, input.words].filter(Boolean).join('  ')) ?? input.title ?? input.url ?? input.description ?? '';
}
/** Bash → Shell, mcp__agentdeck__jira_get_issue → Jira Get Issue, a graphify command → Code Graph. */
export function toolName(name: string, input: any): string {
  const cmd = typeof input?.command === 'string' ? input.command.trim() : '';
  if (/^graphify\b/.test(cmd)) return 'Code Graph';
  if (/(^|\s)(pytest|npm (run )?test|cargo test|jest|vitest)\b/.test(cmd)) return 'Tests';
  if (/^git\b/.test(cmd)) return 'Git';
  const known: Record<string, string> = { Bash: 'Shell', PowerShell: 'PowerShell', shell: 'Shell', Read: 'Read', Edit: 'Edit', MultiEdit: 'Edit', Write: 'Write', edit: 'Edit',
    Grep: 'Search', Glob: 'Find Files', WebFetch: 'Web', WebSearch: 'Web Search', web_search: 'Web Search', TodoWrite: 'To-Dos', Task: 'Sub-Agent', Agent: 'Sub-Agent', Skill: 'Skill', ToolSearch: 'Load Tools' };
  if (known[name]) return known[name];
  const mcp = /^mcp__.+?__(.+)$/.exec(name) ?? /^[^.]+\.(.+)$/.exec(name);
  if (mcp) return cap(mcp[1].replace(/_/g, ' '));
  return cap(name.replace(/_/g, ' '));
}

type Block = { kind: 'msg'; m: Message } | { kind: 'tools'; uses: Message[]; results: Map<string, Message>; orphans: Message[] } | { kind: 'who'; label: string; id: string } | { kind: 'card'; c: Card };

/** Groups consecutive tool calls into one box, labels who is speaking, and puts command cards where they were shown. */
function toBlocks(messages: Message[], accounts: Map<string, AiAccount>, cards: Card[]): Block[] {
  const out: Block[] = [];
  const left = [...cards]; // a card's id is the time it was shown
  let lastWho = '';
  for (const m of messages) {
    // Not between a tool call and its result.
    if (!m.kind.startsWith('tool_')) while (left.length && left[0].id <= m.created_at) out.push({ kind: 'card', c: left.shift()! });
    if (m.role === 'user') { out.push({ kind: 'who', label: 'You', id: 'w' + m.id }); lastWho = 'You'; out.push({ kind: 'msg', m }); continue; }
    if (m.kind === 'tool_use' || m.kind === 'tool_result') {
      let box = out[out.length - 1];
      if (box?.kind !== 'tools') { box = { kind: 'tools', uses: [], results: new Map(), orphans: [] }; out.push(box); }
      if (m.kind === 'tool_use') box.uses.push(m);
      else if (m.content?.id && box.uses.some((u) => u.content?.id === m.content.id)) box.results.set(m.content.id, m);
      else box.orphans.push(m);
      continue;
    }
    if (m.role === 'assistant' && m.kind === 'text' && lastWho !== 'agent') {
      const acc = m.ai_account_id ? accounts.get(m.ai_account_id) : undefined;
      const mdl = m.content?.model as string | undefined;
      out.push({ kind: 'who', label: `${acc ? (acc.provider === 'claude' ? 'Claude' : 'Codex') : 'Agent'}${mdl ? ' · ' + modelName(mdl) : ''}`, id: 'w' + m.id });
      lastWho = 'agent';
    }
    out.push({ kind: 'msg', m });
  }
  for (const c of left) out.push({ kind: 'card', c });
  return out;
}

function ToolRow({ use, result }: { use?: Message; result?: Message }) {
  const c = use?.content ?? {};
  const r = result?.content;
  const pending = !!use && !result;
  const out = r ? String(r.output ?? '') : '';
  const detail = use ? (typeof c.input === 'string' ? c.input : JSON.stringify(c.input, null, 2)) : '';
  return (
    <details className="msg-tool">
      <summary>
        {pending ? <span className="spinner" /> : r?.isError ? <span className="bad">✕</span> : <span className="ok">✓</span>}
        <span className="tname">{use ? toolName(c.name, c.input) : 'Result'}</span>
        <span className="ellipsis grow">{use ? toolSummary(c.input) : out.split('\n')[0].slice(0, 140)}</span>
      </summary>
      {use && <pre>{detail}</pre>}
      {r && <pre>{out || '(No output)'}</pre>}
    </details>
  );
}

function MessageView({ m, accounts }: { m: Message; accounts: Map<string, AiAccount> }) {
  const c = m.content;
  if (m.role === 'user') return <Markdown className="msg-user" text={c.text} />;
  if (m.role === 'error') return <div className="msg-error">{c.text}</div>;
  if (m.kind === 'info' && c.more) return <details className="msg-tool"><summary><Icon name="doc" size={13} /><span className="grow">{c.text}</span></summary><pre>{c.more}</pre></details>;
  if (m.kind === 'info') return <Markdown className="msg-info" text={c.text} />;
  if (m.kind === 'thinking') return <Markdown className="msg-thinking" text={c.text} />;
  if (m.kind === 'result') {
    const acc = m.ai_account_id ? accounts.get(m.ai_account_id) : undefined;
    const tokens = c.usage ? (c.usage.input_tokens ?? 0) + (c.usage.output_tokens ?? 0) + (c.usage.cache_read_input_tokens ?? 0) + (c.usage.cache_creation_input_tokens ?? 0) : 0;
    return (
      <div className="msg-result row">
        <span className="dotc" style={{ background: acc ? providerColor(acc.provider) : 'var(--fg-3)' }} />
        {c.isError ? 'Ended With an Error' : 'Done'}
        {tokens ? ` · ${tokens.toLocaleString()} tokens` : ''}{c.costUsd ? ` · $${c.costUsd.toFixed(3)}` : ''}
      </div>
    );
  }
  return <Markdown className="msg-assistant" text={c.text} />;
}

/** What an agent's step does, on one line, e.g. "Edit …\\src\\labels\\address.ts". */
export const stepText = (name: string, input: any) => `${toolName(name, input)} ${toolSummary(input)}`.trim();

function threadStatus(t: Thread): { cls: string; text: string } {
  if (t.status === 'running') return { cls: 'running', text: '● Running' };
  if (t.resume_at && t.resume_at > Date.now()) return { cls: 'waiting', text: `Resumes at ${clock(t.resume_at)}` };
  return { cls: 'idle', text: timeAgo(t.updated_at) };
}

type Dragging = { drag: string | null; setDrag: (id: string | null) => void; beside?: (id: string) => void };
function ThreadItem({ t, active, drag, setDrag, beside }: { t: Thread; active: boolean } & Dragging) {
  const { key, rest } = splitKey(t.title);
  const st = threadStatus(t);
  const keys = clickable(() => navigate('chat', t.id));
  return (
    <div className={`thread-item ${active ? 'active' : ''} ${drag === t.id ? 'dragging' : ''}`} {...keys} title={beside && !active ? 'Drag it to the right to open it beside the others' : undefined}
      onClick={(e) => (beside && e.ctrlKey ? beside(t.id) : keys.onClick())}
      onKeyDown={(e) => { if (beside && e.ctrlKey && e.key === 'Enter' && e.target === e.currentTarget) { e.preventDefault(); beside(t.id); } else keys.onKeyDown(e); }}
      draggable={!active} onDragStart={(e) => { e.dataTransfer.effectAllowed = 'move'; e.dataTransfer.setData('text/plain', t.id); setTimeout(() => setDrag(t.id)); }} onDragEnd={() => setDrag(null)}>
      {key ? (
        <>
          <div className="row" style={{ gap: 8 }}><span className="key">{key}</span><span className={`st ${st.cls}`}>{st.text}</span></div>
          <div className="title">{rest}</div>
        </>
      ) : (
        <div className="row" style={{ gap: 8, minWidth: 0 }}><span className="title ellipsis grow">{t.title}</span><span className={`st ${st.cls}`}>{st.text}</span></div>
      )}
    </div>
  );
}

function Field({ label, children }: { label: string; children: ReactNode }) {
  return <><dt>{label}</dt><dd>{children}</dd></>;
}

const JOB_KIND: Record<string, string> = { jira_issue: 'Jira Ticket', jira_comment: 'Jira Comments', pr_comment: 'PR Comments', comments: 'Jira and PR Comments', confluence_task: 'Confluence Task' };

function Details({ thread, acc, accounts, clouds, job }: { thread: Thread; acc?: AiAccount; accounts: AiAccount[]; clouds: CloudAccount[]; job?: Job }) {
  const { key } = splitKey(thread.title);
  return (
    <aside className="details">
      {(job || key) && (
        <div className="col" style={{ gap: 6 }}>
          <h3>Ticket</h3>
          <div style={{ fontWeight: 600 }}>{job?.issue_key ?? key}{job ? ` · ${JOB_KIND[job.type] ?? job.type}` : ''}</div>
          {job?.url && <a href={job.url} target="_blank" rel="noreferrer">Open in {job.type === 'confluence_task' ? 'Confluence' : job.type === 'pr_comment' ? 'Bitbucket' : 'Jira'}</a>}
        </div>
      )}
      {(job || key) && <div className="sep" />}
      <dl>
        <Field label="Account">
          <select value={thread.ai_account_id ?? ''} onChange={(e) => act(() => put(`/threads/${thread.id}`, { ai_account_id: e.target.value || null }))}>
            <option value="">Choose an Account</option>
            {accounts.map((a) => <option key={a.id} value={a.id}>{a.label}{a.limited ? ' (Limited)' : ''}</option>)}
          </select>
        </Field>
        <Field label="Folder"><FolderInput key={thread.id} value={thread.cwd ?? ''} placeholder="Choose a Folder" onCommit={(v) => v !== (thread.cwd ?? '') && act(() => put(`/threads/${thread.id}`, { cwd: v }))} /></Field>
        {job?.branch && <Field label="Branch"><span className="mono">{job.branch}</span></Field>}
        {!!clouds.length && <Field label="Cloud"><CloudPicker value={ids(thread.cloud_ids)} clouds={clouds} onChange={(v) => act(() => put(`/threads/${thread.id}`, { cloud_ids: v }))} /></Field>}
        {thread.active_model && !(acc?.provider === 'codex' ? thread.codex_model : thread.model) && <Field label="Last Run Model"><span title={thread.active_model}>{modelName(thread.active_model)}</span></Field>}
        {job && <Field label="Pull Request">{job.pr_url ? <a href={job.pr_url} target="_blank" rel="noreferrer">Open PR</a> : <span className="muted">{job.status === 'failed' ? 'Not Opened' : 'Not Yet'}</span>}</Field>}
      </dl>
      {job?.status === 'running' && job.note && <div className="small muted">{job.note}</div>}
      {job?.error && <div className="error-box">{job.error}</div>}
      {acc && <div className="sep" />}
      {acc && (
        <div className="col" style={{ gap: 8 }}>
          <div className="row" style={{ justifyContent: 'space-between' }}><h3>Usage</h3><button className="btn ghost sm" title="Check usage now" onClick={() => act(() => post('/ai-accounts/usage'))}>Refresh</button></div>
          {acc.limited && <div className="small" style={{ color: 'var(--err)' }}>Limited{acc.limited_until ? ` until ${clock(acc.limited_until)}` : ''}</div>}
          <UsageBars acc={acc} />
        </div>
      )}
      <span className="grow" />
      <button className="btn ghost sm" style={{ alignSelf: 'flex-start', color: 'var(--err)' }} onClick={async () => { if (confirm('Delete this thread?')) { await del(`/threads/${thread.id}`); navigate('chat'); } }}><Icon name="trash" size={13} />Delete Thread</button>
    </aside>
  );
}

/** What was typed but not sent yet, for each thread. */
const drafts = new Map<string, string>();

/** One thread's conversation. `many`: it is one of several side by side. */
function Conversation({ thread, accMap, many, focus, rename, close, only }: { thread: Thread; accMap: Map<string, AiAccount>; many: boolean; focus: boolean; rename: (title: string, save: boolean) => void; close: () => void; only: () => void }) {
  const threadId = thread.id;
  const [messages, setMessages] = useState<Message[]>([]);
  const [text, setText] = useState(drafts.get(threadId) ?? '');
  useEffect(() => { if (text) drafts.set(threadId, text); else drafts.delete(threadId); }, [text, threadId]);
  const [pick, setPick] = useState(0);
  const [cards, setCards] = useState<Card[]>([]);
  const card = (c: Omit<Card, 'id'>) => { stick.current = true; setCards((x) => [...x, { ...c, id: Date.now() + Math.random() }]); };
  const globalCommands = useApi<string[]>('/commands', ['threads']);
  const scroller = useRef<HTMLDivElement>(null);
  const stick = useRef(true);

  useEffect(() => {
    setMessages([]);
    setCards([]);
    if (threadId) void api<Message[]>(`/threads/${threadId}/messages`).then(setMessages).catch(() => {});
  }, [threadId]);
  useEvents((e) => {
    if (e.type === 'message' && e.threadId === threadId) setMessages((m) => (m.some((x) => x.id === e.message.id) ? m : [...m, e.message]));
    if (e.type === 'connected' && threadId) void api<Message[]>(`/threads/${threadId}/messages`).then(setMessages);
  });
  useEffect(() => {
    const el = scroller.current;
    if (el && stick.current) el.scrollTop = el.scrollHeight;
  }, [messages, cards]);

  // Slash-command suggestions: Otium Code's own first, then the CLI's commands and skills (learnt from its last start-up).
  const cliCommands: string[] = useMemo(() => {
    try { const own = thread?.commands ? JSON.parse(thread.commands) : null; return own?.length ? own : globalCommands.data ?? []; } catch { return globalCommands.data ?? []; }
  }, [thread?.commands, globalCommands.data]);
  // Each provider has its own model choice; Codex names its models and skills itself.
  const threadAcc = thread?.ai_account_id ? accMap.get(thread.ai_account_id) : undefined;
  const isCodex = threadAcc?.provider === 'codex';
  const codexInfo = useCodex(isCodex ? threadAcc!.id : null, thread?.cwd ?? '');
  const codexCommands = [{ name: 'review', hint: 'Review the uncommitted changes' }, { name: 'init', hint: 'Write an AGENTS.md for this repository' }, ...(codexInfo?.skills ?? []).filter((k) => !['review', 'init'].includes(k.name) && !LOCAL.some((l) => l.name === k.name))];
  const modelKey = isCodex ? 'codex_model' : 'model';
  const chosen = (isCodex ? thread?.codex_model : thread?.model) || null;
  const models = isCodex ? (codexInfo?.models ?? []).map((m) => m.id) : CLAUDE_MODELS;
  const codexModel = codexInfo?.models.find((m) => (chosen ?? threadAcc?.model ? m.id === (chosen ?? threadAcc?.model) : m.default));
  const efforts = isCodex && codexModel?.efforts.length ? codexModel.efforts : EFFORTS;
  type Sug = { label: string; hint: string; insert: string; run: boolean };
  const slash = /^\/(\S*)$/.exec(text);
  const argMatch = /^\/(model|effort|mode)\s+(\S*)$/.exec(text);
  const suggestions: Sug[] = useMemo(() => {
    if (argMatch && thread) {
      const [, cmd, q] = argMatch;
      const acc0 = thread.ai_account_id ? accMap.get(thread.ai_account_id) : undefined;
      const opts: [string, string, boolean][] = cmd === 'model'
        ? [['default', acc0?.model ? `Account default (${modelName(acc0.model)})` : 'Account default', !chosen], ...models.map((m) => [m, modelName(m), chosen === m] as [string, string, boolean])]
        : cmd === 'effort'
          ? [['default', 'Default', !thread.effort], ...efforts.map((x) => [x, EFFORT_LABEL[x] ?? cap(x), thread.effort === x] as [string, string, boolean])]
          : Object.entries(MODE_LABEL).map(([k, v]) => [k, v, thread.permission_mode === k] as [string, string, boolean]);
      return opts.filter(([v, l]) => v.includes(q.toLowerCase()) || l.toLowerCase().startsWith(q.toLowerCase()))
        .map(([v, l, cur]) => ({ label: `/${cmd} ${v}`, hint: l + (cur ? '  · Current' : ''), insert: `/${cmd} ${v}`, run: true }));
    }
    if (!slash) return [];
    const q = slash[1].toLowerCase();
    const local = LOCAL.filter((c) => c.name.startsWith(q)).map((c) => ({ label: '/' + c.name, hint: c.hint, insert: c.args ? `/${c.name} ` : `/${c.name}`, run: !c.args }));
    const cli = isCodex ? codexCommands.filter((c) => c.name.toLowerCase().includes(q)).map((c) => ({ label: '/' + c.name, hint: c.hint, insert: `/${c.name} `, run: false })) : cliCommands.filter((c) => !LOCAL.some((l) => l.name === c) && c.toLowerCase().includes(q))
      .sort((a, b) => Number(!a.toLowerCase().startsWith(q)) - Number(!b.toLowerCase().startsWith(q)) || a.localeCompare(b))
      .map((c) => ({ label: '/' + c, hint: c.includes(':') ? 'Skill · sent to the agent' : 'Sent to the agent', insert: `/${c} `, run: false }));
    return [...local, ...cli].slice(0, 12);
  }, [slash?.[1], argMatch?.[0], cliCommands, codexInfo, chosen, thread?.effort, thread?.permission_mode, accMap]);
  useEffect(() => setPick(0), [slash?.[1], argMatch?.[0]]);

  /** Handle Otium Code's own commands; returns true if the text was one. The reply shows as a card in the chat. */
  const runLocal = async (raw: string): Promise<boolean> => {
    if (!thread) return false;
    const other = isCodex && /^\/([\w:-]+)(\s|$)/.exec(raw.trim());
    if (other && codexInfo?.models.length && !LOCAL.some((l) => l.name === other[1]) && !codexCommands.some((c) => c.name === other[1])) {
      card({ title: `Codex has no /${other[1]} here`, lines: ['Type / to see what it has. Codex\'s own screen commands, like /compact, only work in its terminal.'] });
      return true;
    }
    const m = /^\/(\w+)(?:\s+(.*))?$/.exec(raw.trim());
    if (!m || !LOCAL.some((c) => c.name === m[1])) return false;
    const [, cmd, arg = ''] = m;
    let value = arg.trim().toLowerCase();
    if (value === 'default') value = '';
    const a0 = thread.ai_account_id ? accMap.get(thread.ai_account_id) : undefined;
    if (cmd === 'model') {
      if (!arg.trim()) { setText('/model '); return true; } // no argument: show the list
      if (isCodex ? /^(claude|fable|opus|sonnet|haiku)/.test(value) : /^(gpt|codex)/.test(value)) { card({ title: 'Wrong provider', lines: [`${modelName(value)} is a ${isCodex ? 'Claude' : 'Codex'} model. Choose a ${isCodex ? 'Claude' : 'Codex'} account for this thread first.`] }); return true; }
      await act(() => put(`/threads/${thread.id}`, { [modelKey]: value || null }));
      card({ title: value ? `Model set to ${modelName(value)}` : `Model reset to the account default${a0?.model ? ` (${modelName(a0.model)})` : ''}` });
    }
    if (cmd === 'effort') {
      if (!arg.trim()) { setText('/effort '); return true; }
      if (value && !efforts.includes(value)) { card({ title: 'Unknown effort', lines: [`Choose one of: ${efforts.map((x) => EFFORT_LABEL[x] ?? cap(x)).join(', ')}`] }); return true; }
      await act(() => put(`/threads/${thread.id}`, { effort: value || null }));
      card({ title: value ? `Effort set to ${EFFORT_LABEL[value] ?? cap(value)}` : 'Effort reset to default' });
    }
    if (cmd === 'mode') {
      if (!arg.trim()) { setText('/mode '); return true; }
      const k = Object.keys(MODE_LABEL).find((x) => x === value || MODE_LABEL[x].toLowerCase().startsWith(value));
      if (!k) { card({ title: 'Unknown mode', lines: ['Choose one of: Edit Files, Auto, Full Access'] }); return true; }
      await act(() => put(`/threads/${thread.id}`, { permission_mode: k }));
      card({ title: `Mode set to ${MODE_LABEL[k]}` });
    }
    if (cmd === 'usage') {
      if (!a0) { card({ title: 'No account', lines: ['Choose an account in the panel on the right first.'] }); return true; }
      await act(() => post('/ai-accounts/usage'));
      const fresh = (await api<AiAccount[]>('/ai-accounts')).find((x) => x.id === a0.id) ?? a0;
      card({ title: `Usage · ${fresh.label}`, usage: fresh });
    }
    if (cmd === 'status') {
      card({ title: 'Status', lines: [
        `Account: ${a0?.label ?? 'None'}${a0?.limited ? ` (Limited: ${a0.limited_reason})` : ''}`,
        `Model: ${chosen || a0?.model ? modelName((chosen ?? a0?.model)!) : isCodex && codexModel ? `${codexModel.name} (Codex's default)` : 'Account default'}${thread.active_model ? ` (last run: ${modelName(thread.active_model)})` : ''}`,
        `Effort: ${thread.effort ? EFFORT_LABEL[thread.effort] ?? cap(thread.effort) : 'Default'}`,
        `Mode: ${MODE_LABEL[thread.permission_mode]}`,
        `Folder: ${thread.cwd || 'Not set (uses the default folder)'}`,
        `Session: ${thread.session_id ? 'Continues the previous conversation' : 'New'}`,
      ] });
    }
    if (cmd === 'clear' || cmd === 'new') { await act(() => post(`/threads/${thread.id}/clear`)); card({ title: 'Started a fresh conversation', lines: ['The agent no longer sees the messages above.'] }); }
    if (cmd === 'help') card({ title: 'Commands', lines: [
      ...LOCAL.map((c) => `/${c.name} — ${c.hint}`),
      isCodex ? `Sent to Codex: ${codexCommands.map((c) => '/' + c.name).join(' ')}` : cliCommands.length ? `Sent to the agent: ${cliCommands.slice(0, 60).map((c) => '/' + c).join(' ')}${cliCommands.length > 60 ? ' …' : ''}` : 'The agent\'s own commands and skills appear here after its first reply.',
    ] });
    return true;
  };

  /** Picking a suggestion: commands that need a choice open their list; the rest run (or fill in, for agent commands). */
  const choose = (c: Sug) => {
    if (c.run) { setText(c.insert); void sendText(c.insert); } else setText(c.insert);
  };
  const sendText = async (body: string) => {
    if (!thread || !body.trim()) return;
    if (await runLocal(body)) { setText((t) => (t === body ? '' : t)); return; }
    setText('');
    stick.current = true;
    await act(() => post(`/threads/${thread.id}/send`, { text: body }));
  };
  const send = async () => {
    if (!thread || !text.trim()) return;
    const body = text;
    if (await runLocal(body)) { if (text === body) setText((t) => (t === body ? '' : t)); return; }
    setText('');
    if (thread.title === 'New thread' && !body.trim().startsWith('/')) void put(`/threads/${thread.id}`, { title: body.slice(0, 60) });
    stick.current = true;
    await act(() => post(`/threads/${thread.id}/send`, { text: body }));
  };
  const running = thread?.status === 'running';
  const acc = thread?.ai_account_id ? accMap.get(thread.ai_account_id) : undefined;
  const blocks = useMemo(() => toBlocks(messages, accMap, cards), [messages, accMap, cards]);
  const head = splitKey(thread.title);
  const status = threadStatus(thread);
  const modelDefault = acc?.model ? `${modelName(acc.model)} (Default)` : isCodex && codexInfo?.models.some((m) => m.default) ? `${modelName(codexInfo.models.find((m) => m.default)!.id)} (Default)` : 'Default Model';

  return (
        <section className={`conv${many ? ' pane' : ''}${many && focus ? ' focus' : ''}`} aria-label={thread.title}>
          <div className="conv-head">
            {head?.key && <span className="key">{head.key}</span>}
            {many && <span className={`st ${status.cls}`}>{status.text}</span>}
            {many && <span className="grow" />}
            {many && <button className="btn ghost icon" title="Show Only This" aria-label="Show Only This" onClick={only}><Icon name="full" size={14} /></button>}
            {many && <button className="btn ghost icon" title="Close" aria-label="Close" onClick={close}><Icon name="x" size={14} /></button>}
            <input className="title-input" aria-label="Thread title" title={many ? thread.title : undefined} value={head?.key ? head.rest : thread.title}
              onChange={(e) => rename(head?.key ? `${head.key}: ${e.target.value}` : e.target.value, false)} onBlur={() => rename(thread.title, true)} />
          </div>
          <div className="messages" ref={scroller} onScroll={(e) => { const el = e.currentTarget; stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 80; }}>
            <div className="messages-inner">
              {blocks.map((b) => b.kind === 'who' ? <div key={b.id} className="who">{b.label}</div>
                : b.kind === 'card' ? (
                  <div key={b.c.id} className="local-card">
                    <div className="lc-title">{b.c.title}</div>
                    {b.c.lines?.map((l, i) => <div key={i} className="lc-line">{l}</div>)}
                    {b.c.usage && <UsageBars acc={b.c.usage} />}
                  </div>
                )
                : b.kind === 'tools' ? (
                  <div key={'t' + (b.uses[0]?.id ?? b.orphans[0]?.id)} className="tools">
                    {b.uses.map((u) => <ToolRow key={u.id} use={u} result={u.content?.id ? b.results.get(u.content.id) : undefined} />)}
                    {b.orphans.map((r) => <ToolRow key={r.id} result={r} />)}
                  </div>
                ) : <MessageView key={b.m.id} m={b.m} accounts={accMap} />)}
              {running && <div className="working"><span className="spinner" />Working… Send a message to interrupt.</div>}
              {!running && thread.resume_at && thread.resume_at > Date.now() && <div className="msg-info">Continues automatically at {clock(thread.resume_at)}{thread.resume_note ? ` · ${thread.resume_note}` : ''}</div>}
              {!messages.length && <div className="empty">Ask the agent to do something in <span className="mono">{thread.cwd || 'a folder'}</span></div>}
            </div>
          </div>
          <div className="composer">
            <div className="composer-box">
              {!!suggestions.length && (
                <div className="slash-menu">
                  {suggestions.map((c, i) => (
                    <div key={c.label} className={`slash-item ${i === pick ? 'on' : ''}`} onMouseDown={(e) => { e.preventDefault(); choose(c); }}>
                      <span className="mono">{c.label}</span><span className="small muted ellipsis">{c.hint}</span>
                    </div>
                  ))}
                </div>
              )}
              <textarea aria-label="Message" placeholder={running ? 'The agent is working. A new message stops it and goes next.' : 'Reply, or type / for commands'} value={text} onChange={(e) => setText(e.target.value)}
                onKeyDown={(e) => {
                  if (suggestions.length) {
                    if (e.key === 'ArrowDown') { e.preventDefault(); setPick((p) => (p + 1) % suggestions.length); return; }
                    if (e.key === 'ArrowUp') { e.preventDefault(); setPick((p) => (p - 1 + suggestions.length) % suggestions.length); return; }
                    if (e.key === 'Tab') { e.preventDefault(); setText(suggestions[pick].insert); return; }
                    if (e.key === 'Enter' && !e.shiftKey) { e.preventDefault(); choose(suggestions[pick]); return; }
                    if (e.key === 'Escape') { setText(''); return; }
                  }
                  if (e.key === 'Enter' && !e.shiftKey) { e.preventDefault(); void send(); }
                }} />
              <div className="row wrap" style={{ gap: 6 }}>
                <select className="chip" aria-label="Model" title="Model (or type /model)" value={chosen ?? ''} onChange={(e) => act(() => put(`/threads/${thread.id}`, { [modelKey]: e.target.value || null }))}>
                  <option value="">{modelDefault}</option>
                  {models.map((m) => <option key={m} value={m}>{modelName(m)}</option>)}
                  {chosen && !models.includes(chosen) && <option value={chosen}>{modelName(chosen)}</option>}
                </select>
                <select className="chip wide" aria-label="Effort" title="Reasoning effort (or type /effort)" value={thread.effort ?? ''} onChange={(e) => act(() => put(`/threads/${thread.id}`, { effort: e.target.value || null }))}>
                  <option value="">Default Effort</option>
                  {[...efforts, ...(thread.effort && !efforts.includes(thread.effort) ? [thread.effort] : [])].map((x) => <option key={x} value={x}>{EFFORT_LABEL[x] ?? cap(x)} Effort</option>)}
                </select>
                <select className={`chip wide ${thread.permission_mode !== 'edits' ? 'on' : ''}`} aria-label="Mode" value={thread.permission_mode} onChange={(e) => act(() => put(`/threads/${thread.id}`, { permission_mode: e.target.value }))}
                  title="Edit Files: asks before commands. Auto: runs commands, except those your settings.json denies and destructive ones like rm -rf. Full Access: runs everything.">
                  <option value="edits">Edit Files</option>
                  <option value="auto">Auto</option>
                  <option value="full">Full Access</option>
                </select>
                <span className="grow" />
                {running && <button className="btn" onClick={() => post(`/threads/${thread.id}/cancel`)}><Icon name="stop" size={12} />Stop</button>}
                <button className="send" disabled={!text.trim()} onClick={send} title={running ? 'Stops the current turn, then sends this' : undefined}>{running ? 'Interrupt & Send' : 'Send'}</button>
              </div>
            </div>
          </div>
        </section>
  );
}

export default function Chat({ threadId }: { threadId?: string }) {
  const threads = useApi<Thread[]>('/threads', ['threads']);
  const accounts = useApi<AiAccount[]>('/ai-accounts', ['accounts']);
  const clouds = useApi<CloudAccount[]>('/cloud-accounts', ['accounts']);
  const jobs = useApi<{ active: Job[]; recent: Job[] }>('/jobs', ['jobs']);
  const accMap = useMemo(() => new Map((accounts.data ?? []).map((a) => [a.id, a])), [accounts.data]);
  // The threads side by side, in order; one that was deleted is left out.
  const open = useMemo(() => [...new Set((threadId ?? '').split('/'))].slice(0, MAX_PANES).map((id) => threads.data?.find((t) => t.id === id)).filter((t): t is Thread => !!t), [threadId, threads.data]);
  const thread: Thread | undefined = open[0];
  const ids = open.map((t) => t.id);
  const many = open.length > 1;
  const [picked, setPicked] = useState(focused());
  const at = ids.includes(picked) ? picked : ids[ids.length - 1] ?? '';
  useEffect(() => { if (threads.data) shown(ids, at); }, [ids.join('/'), at, !!threads.data]);
  useEffect(() => {
    const f = (e: Event) => setPicked((e as CustomEvent<string>).detail);
    window.addEventListener('agentdeck:pane', f);
    return () => window.removeEventListener('agentdeck:pane', f);
  }, []);
  // Always by this page's own list of panes, whatever `navigate` would do with a single thread.
  const show = (list: string[], pick?: string) => { shown(list, pick ?? at); if (pick) setPicked(pick); location.hash = `/chat${list.length ? '/' + list.join('/') : ''}`; };
  const beside = (id: string) => { if (ids.includes(id)) setPicked(id); else if (ids.length < MAX_PANES) show([...ids, id], id); else show(ids.map((x) => (x === at ? id : x)), id); };
  // On a small window the panes scroll sideways: the one in use is always in view.
  const row = useRef<HTMLDivElement>(null);
  useEffect(() => { row.current?.querySelector(`[data-pane="${at}"]`)?.scrollIntoView({ inline: 'nearest', block: 'nearest' }); }, [at, ids.join('/')]);
  const [drag, setDrag] = useState<string | null>(null);
  const dragging: Dragging = { drag, setDrag, beside: ids.length ? beside : undefined };
  const [over, setOver] = useState('');
  const details = !!thread && !many && !drag; // makes room while a thread is dragged over
  const drop = (key: string, f: (id: string) => void) => drag ? {
    onDragOver: (e: React.DragEvent) => { e.preventDefault(); setOver(key); }, onDragLeave: () => setOver(''),
    onDrop: (e: React.DragEvent) => { e.preventDefault(); const id = drag; setDrag(null); setOver(''); f(id); } } : {};
  const job = useMemo(() => [...(jobs.data?.active ?? []), ...(jobs.data?.recent ?? [])].find((j) => thread && (j.thread_id === thread.id || j.id === thread.job_id)), [jobs.data, thread?.id, thread?.job_id]);
  const rename = (id: string) => (title: string, save: boolean) => { if (save) void put(`/threads/${id}`, { title }); else threads.setData(threads.data!.map((t) => (t.id === id ? { ...t, title } : t))); };

  const newThread = async () => {
    const first = accounts.data?.find((a) => !a.limited) ?? accounts.data?.[0];
    const t = await act(() => post<Thread>('/threads', { title: 'New thread', ai_account_id: first?.id ?? null }));
    if (t) navigate('chat', t.id);
  };
  const all = threads.data ?? [];
  const side = useTable(all, { text: (t) => `${t.title} ${t.cwd ?? ''}`, pageSize: 30, filters: [
    { key: 'kind', label: 'Threads', options: [{ value: 'planner', label: 'Planner Only' }, { value: 'chat', label: 'Chats Only' }], match: (t, v) => (v === 'planner') === !!t.job_id },
    { key: 'state', label: 'States', options: [{ value: 'running', label: 'Running' }, { value: 'resume', label: 'Resuming Later' }, { value: 'idle', label: 'Idle' }],
      match: (t, v) => v === 'running' ? t.status === 'running' : v === 'resume' ? !!t.resume_at && t.resume_at > Date.now() : t.status !== 'running' && !(t.resume_at && t.resume_at > Date.now()) },
  ] });
  const plannerThreads = side.rows.filter((t) => t.job_id);
  const chatThreads = side.rows.filter((t) => !t.job_id);

  return (
    <div className="chat" style={{ gridTemplateColumns: details ? undefined : `${many ? 244 : 288}px minmax(0, 1fr)` }}>
      <aside className="threads">
        <div className="threads-head">
          <b>Threads</b>
          <button className="btn sm primary" onClick={newThread}><Icon name="plus" size={13} />New Thread</button>
        </div>
        <div className="side-filter">
          <TableBar compact q={side.q} total={side.all.length} setQ={side.setQ} placeholder="Filter Threads" filters={side.filters} values={side.values} setValue={side.setValue} active={side.active} clear={side.clear} />
        </div>
        <div className="threads-list" style={{ padding: '0 8px 8px' }}>
          {!!plannerThreads.length && <div className="side-label">Planner</div>}
          {plannerThreads.map((t) => <ThreadItem key={t.id} t={t} active={ids.includes(t.id)} {...dragging} />)}
          <div className="side-label">Chats</div>
          {chatThreads.map((t) => <ThreadItem key={t.id} t={t} active={ids.includes(t.id)} {...dragging} />)}
          {!chatThreads.length && !side.active && side.page === 0 && <div className="small muted" style={{ padding: '4px 10px' }}>No chats yet. Press Ctrl N to start one.</div>}
          {side.active && !side.filtered.length && <NoMatches clear={side.clear} />}
          {<div className="side-pager"><Pager page={side.page} size={side.size} total={side.filtered.length} shown={side.rows.length} setPage={side.setPage} /></div>}
        </div>
      </aside>

      {!open.length ? (
        <div className="empty" style={{ alignSelf: 'center' }}>
          <p style={{ fontFamily: 'var(--serif)', fontSize: 22, color: 'var(--fg)', margin: '0 0 6px' }}>Pick a thread, or start a new one.</p>
          <p className="small">New Thread: Ctrl N · Search: Ctrl K</p>
          {!accounts.data?.length && <p><a href="#/connections">Add a Claude or Codex account first →</a></p>}
        </div>
      ) : (
        <div ref={row} className={many || drag ? 'panes' : 'panes one'} {...(ids.length < MAX_PANES ? drop('new', beside) : {})}>
          {open.map((t) => (
            <div key={t.id} data-pane={t.id} className={`pane-slot${over === t.id ? ' over' : ''}`} onMouseDown={() => setPicked(t.id)} onFocus={() => setPicked(t.id)}
              {...(ids.length >= MAX_PANES ? drop(t.id, (id) => show(ids.map((x) => (x === t.id ? id : x)), id)) : {})}>
              <Conversation thread={t} accMap={accMap} many={many} focus={t.id === at} rename={rename(t.id)} close={() => show(ids.filter((x) => x !== t.id))} only={() => show([t.id], t.id)} />
            </div>
          ))}
          {drag && ids.length < MAX_PANES && <div className={`pane-drop${over === 'new' ? ' over' : ''}`}>Drop to Open Here</div>}
        </div>
      )}
      {thread && details && <Details thread={thread} acc={thread.ai_account_id ? accMap.get(thread.ai_account_id) : undefined} accounts={accounts.data ?? []} clouds={clouds.data ?? []} job={job} />}
    </div>
  );
}
