import { useEffect, useState } from 'react';
import { api, useApi, useEvents, connected, post, type Job, type AiAccount, type Thread } from './api';
import { applyTheme, savedTheme } from './theme';
import { plainText } from './components/markdown';
import { Modal, Icon, Toasts, toast, act } from './components/ui';
import CommandMenu from './components/CommandMenu';
import Chat from './pages/Chat';
import Planner from './pages/Planner';
import Atlassian from './pages/Atlassian';
import Graph from './pages/Graph';
import Connections from './pages/Connections';
import Results from './pages/Results';
import Audit from './pages/Audit';
import Skills from './pages/Skills';
import { place } from './panes';
import Setup from './pages/Setup';
import Settings from './pages/Settings';
import Comments from './pages/Comments';
import PullRequests from './pages/PullRequests';
import Review from './pages/Review';

export type Route = { page: string; arg?: string };
const parse = (): Route => {
  const [page, ...rest] = location.hash.replace(/^#\/?/, '').split('/');
  return { page: page || 'chat', arg: rest.join('/') || undefined };
};
export const navigate = (page: string, arg?: string) => {
  if (page === 'chat' && !arg?.includes('/')) arg = place(arg);
  location.hash = `/${page}${arg ? '/' + arg : ''}`; };

const NAV = [
  { id: 'chat', icon: 'chat', label: 'Threads' },
  { id: 'planner', icon: 'planner', label: 'Planner' },
  { id: 'comments', icon: 'comment', label: 'Comments' },
  { id: 'prs', icon: 'pr', label: 'Pull Requests' },
  { id: 'atlassian', icon: 'jira', label: 'Jira & Confluence' },
  { id: 'graph', icon: 'graph', label: 'Projects' },
  { id: 'connections', icon: 'plug', label: 'Connections' },
  { id: 'results', icon: 'chart', label: 'Results' },
  { id: 'skills', icon: 'shield', label: 'Skills' },
];

const KEYS: [string, string][] = [['Ctrl K', 'Search threads and tickets, or run a command'], ['Ctrl N', 'New thread'], ['Ctrl 1 to 9', 'Switch page, in the order of the icons on the left'], ['Tab / Shift Tab', 'Next or previous control'], ['Enter or Space', 'Open the selected row or press the button'],
  ['Ctrl Enter on a thread', 'Threads: open it beside the others'], ['Alt ↑ / Alt ↓', 'Planner: move the selected waiting job'], ['Delete', 'Projects: remove the selected link'], ['Ctrl Enter', 'Review: add the comment'], ['Esc', 'Close a window or menu'], ['?', 'This list']];
function Shortcuts() {
  const [open, setOpen] = useState(false);
  useEffect(() => {
    const show = () => setOpen(true);
    const k = (e: KeyboardEvent) => { const t = e.target as HTMLElement; if (e.key === '?' && !e.ctrlKey && !e.altKey && !/^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName) && !t.isContentEditable) setOpen(true); };
    window.addEventListener('agentdeck:keys', show); window.addEventListener('keydown', k);
    return () => { window.removeEventListener('agentdeck:keys', show); window.removeEventListener('keydown', k); };
  }, []);
  if (!open) return null;
  return <Modal title="Keyboard Shortcuts" onClose={() => setOpen(false)}>{KEYS.map(([k, v]) => <div key={k} className="row"><span className="kbd" style={{ minWidth: 110, textAlign: 'center' }}>{k}</span><span>{v}</span></div>)}</Modal>;
}

const SLIM = 'agentdeck.sidebar';
/** The sidebar with names, or icons only: as chosen, otherwise by the window's width. */
function useSlim(): [boolean, () => void] {
  const [chosen, setChosen] = useState(localStorage.getItem(SLIM));
  const [narrow, setNarrow] = useState(window.innerWidth < 1200);
  useEffect(() => {
    const f = () => setNarrow(window.innerWidth < 1200);
    window.addEventListener('resize', f);
    return () => window.removeEventListener('resize', f);
  }, []);
  const slim = chosen ? chosen === 'icons' : narrow;
  return [slim, () => { const v = slim ? 'names' : 'icons'; localStorage.setItem(SLIM, v); setChosen(v); }];
}

export default function App() {
  const [slim, flip] = useSlim();
  const [route, setRoute] = useState<Route>(parse());
  const [online] = useState(connected);
  // The theme is also kept with the other settings: take it from there if this window's copy differs.
  useEffect(() => { void api<Record<string, string>>('/settings').then((s) => { if (s.theme && s.theme !== savedTheme()) applyTheme(s.theme); if (s.setup_done !== '1' && !location.hash.replace(/^#\/?/, '')) navigate('setup'); }).catch(() => {}); }, []);
  useEffect(() => {
    const f = () => setRoute(parse());
    window.addEventListener('hashchange', f);
    return () => window.removeEventListener('hashchange', f);
  }, []);
  const jobs = useApi<{ active: Job[] }>('/jobs', ['jobs']);
  const activeCount = jobs.data?.active.length ?? 0;
  const accounts = useApi<AiAccount[]>('/ai-accounts', ['accounts']);
  const prUnread = useApi<{ unread: number }>('/prs/unread', ['prs']).data?.unread ?? 0;
  const toDecide = useApi<{ count: number }>('/comments/count', ['comments']).data?.count ?? 0;
  // Ctrl N: new thread · Ctrl 1–7: switch page, one per icon (Ctrl K is handled by the command menu).
  useEffect(() => {
    const k = (e: KeyboardEvent) => {
      if (!(e.ctrlKey || e.metaKey) || e.altKey || e.shiftKey) return;
      const n = Number(e.key);
      if (n >= 1 && n <= NAV.length) { e.preventDefault(); navigate(NAV[n - 1].id); }
      if (e.key.toLowerCase() === 'n') {
        e.preventDefault();
        const first = accounts.data?.find((a) => !a.limited) ?? accounts.data?.[0];
        void act(() => post<Thread>('/threads', { title: 'New thread', ai_account_id: first?.id ?? null })).then((t) => t && navigate('chat', t.id));
      }
    };
    window.addEventListener('keydown', k);
    return () => window.removeEventListener('keydown', k);
  }, [accounts.data]);
  useEvents((e) => {
    if (e.type === 'log' && e.level !== 'info') toast(e.text, e.level === 'error' ? 'error' : 'info');
    if (e.type === 'log' && e.level === 'info' && /Planner: added|done →/.test(e.text)) toast(e.text);
    if (e.type === 'notify') {
      const text = plainText(e.text);
      toast(`${e.title}: ${text}`);
      // A Windows notification too, when the app isn't in front.
      try {
        if (document.hidden && 'Notification' in window && Notification.permission === 'granted') {
          const n = new Notification(e.title, { body: text });
          n.onclick = () => { window.focus(); if (e.page) navigate(e.page, e.arg); };
        }
      } catch { /* not supported */ }
    }
  });

  return (
    <div className={`app${slim ? ' slim' : ''}`}>
      <nav className="rail">
        <div className="brand"><div className="logo"><svg width="26" height="26" viewBox="0 0 64 64" fill="none" strokeWidth="5.6" strokeLinecap="round" strokeLinejoin="round" role="img" aria-label="Otium Code"><path d="M20 21L9.500 32L20 43" stroke="#17181c"/><path d="M44 21L54.500 32L44 43" stroke="#17181c"/><path d="M24.500 31C27 38.500 37 38.500 39.500 31" stroke="#e5402b"/></svg></div><span className="name">Otium Code</span></div>
        {NAV.map((n, i) => (
          <button key={n.id} title={`${n.label}  (Ctrl ${i + 1})`} aria-label={n.label} className={route.page === n.id || (n.id === 'planner' && route.page === 'review') ? 'active' : ''} onClick={() => navigate(n.id)}>
            <Icon name={n.icon} size={18} /><span className="name">{n.label}</span>
            {n.id === 'planner' && activeCount > 0 && <span className="badge">{activeCount}</span>}
            {n.id === 'comments' && toDecide > 0 && <span className="badge alert" title={`${toDecide} waiting for your decision`}>{toDecide}</span>}
            {n.id === 'prs' && prUnread > 0 && <span className="badge alert" title={`${prUnread} new PR comments`}>{prUnread}</span>}
          </button>
        ))}
        <div className="spacer" />
        {!online && <div className="state" title="Not Connected"><span className="dot" style={{ background: 'var(--err)' }} /><span className="name">Not Connected</span></div>}
        <button title={slim ? 'Show Names' : 'Icons Only'} aria-label={slim ? 'Show Names' : 'Icons Only'} onClick={flip}><Icon name={slim ? 'right' : 'left'} size={18} /><span className="name">Icons Only</span></button>
        <button title="Settings" aria-label="Settings" className={route.page === 'settings' ? 'active' : ''} onClick={() => navigate('settings')}><Icon name="settings" size={18} /><span className="name">Settings</span></button>
      </nav>
      <main style={{ minWidth: 0, minHeight: 0 }}>
        {route.page === 'chat' && <Chat threadId={route.arg} />}
        {route.page === 'planner' && <Planner />}
        {route.page === 'comments' && <Comments />}
        {route.page === 'prs' && <PullRequests />}
        {route.page === 'review' && <Review key={route.arg} arg={route.arg} />}
        {route.page === 'atlassian' && <Atlassian arg={route.arg} />}
        {route.page === 'graph' && <Graph arg={route.arg} />}
        {route.page === 'connections' && <Connections />}
        {route.page === 'settings' && <Settings />}
        {route.page === 'results' && <Results />}
        {route.page === 'audit' && <Audit />}
        {route.page === 'skills' && <Skills />}
        {route.page === 'setup' && <Setup />}
      </main>
      <CommandMenu />
      <Shortcuts />
      <Toasts />
    </div>
  );
}
