import { open as openDialog } from '@tauri-apps/plugin-dialog';
import { useEffect, useRef, useState, type ReactNode, type CSSProperties, type KeyboardEvent as KeyEvent } from 'react';
import type { AiAccount } from '../api';

// ---------- icons (lucide-style, inline) ----------
const paths: Record<string, ReactNode> = {
  folder: <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" />,
  chat: <path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z" />,
  comment: <><path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z" /><path d="M8 8.500h8M8 12h5" /></>,
  planner: <><path d="M8 6h13M8 12h13M8 18h13" /><path d="M3 6h.01M3 12h.01M3 18h.01" /></>,
  jira: <><path d="M12 2 2 12l10 10 10-10z" /><path d="m12 8-4 4 4 4 4-4z" /></>,
  graph: <><circle cx="5" cy="6" r="2.5" /><circle cx="19" cy="6" r="2.5" /><circle cx="12" cy="18" r="2.5" /><path d="M7.5 6h9M6.3 8.2l4.4 7.6M17.7 8.2l-4.4 7.6" /></>,
  plug: <><path d="M12 22v-5M9 8V2M15 8V2" /><path d="M18 8v5a4 4 0 0 1-4 4h-4a4 4 0 0 1-4-4V8z" /></>,
  settings: <><circle cx="12" cy="12" r="3" /><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z" /></>,
  plus: <path d="M12 5v14M5 12h14" />,
  search: <><circle cx="11" cy="11" r="7" /><path d="m20 20-3.5-3.5" /></>,
  trash: <><path d="M3 6h18M8 6V4h8v2M19 6l-1 14H6L5 6" /></>,
  stop: <rect x="6" y="6" width="12" height="12" rx="2" />,
  send: <path d="m5 12 14-7-4 14-3-6z" />,
  play: <path d="m7 4 13 8-13 8z" />,
  pause: <><path d="M8 5v14M16 5v14" /></>,
  refresh: <><path d="M21 12a9 9 0 1 1-3-6.7L21 8" /><path d="M21 3v5h-5" /></>,
  external: <><path d="M15 3h6v6M10 14 21 3" /><path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6" /></>,
  shield: <path d="M12 3l8 3v6c0 4.5-3.2 8-8 9.5C7.2 20 4 16.500 4 12V6zM9 12l2 2 4-4" />,
  chart: <path d="M4 20V10M10 20V4M16 20v-7M21 20H3" />,
  up: <path d="m18 15-6-6-6 6" />,
  down: <path d="m6 9 6 6 6-6" />,
  check: <path d="M20 6 9 17l-5-5" />,
  full: <path d="M14 4h6v6M20 4l-7 7M10 20H4v-6M4 20l7-7" />,
  x: <path d="M18 6 6 18M6 6l12 12" />,
  git: <><circle cx="6" cy="6" r="2.5" /><circle cx="6" cy="18" r="2.5" /><circle cx="18" cy="9" r="2.5" /><path d="M6 8.5v7M18 11.5c0 4-6 3-11 5" /></>,
  bot: <><rect x="4" y="8" width="16" height="12" rx="3" /><path d="M12 4v4M9 14h.01M15 14h.01" /></>,
  rule: <><path d="M4 4h16v6H4zM4 14h7v6H4zM15 14h5v6h-5z" /></>,
  repo: <><path d="M4 19.5A2.5 2.5 0 0 1 6.5 17H20V3H6.5A2.5 2.5 0 0 0 4 5.5z" /><path d="M4 19.5A2.5 2.5 0 0 0 6.5 22H20v-5" /></>,
  login: <><path d="M15 3h4a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2h-4M10 17l5-5-5-5M15 12H3" /></>,
  doc: <><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z" /><path d="M14 2v6h6M8 13h8M8 17h5" /></>,
  cloud: <path d="M17.5 19H9a7 7 0 1 1 6.71-9h1.79a4.5 4.5 0 1 1 0 9z" />,
  left: <path d="M15 6l-6 6 6 6" />,
  right: <path d="M9 6l6 6-6 6" />,
  pr: <><circle cx="6" cy="6" r="2.2" /><circle cx="6" cy="18" r="2.2" /><circle cx="18" cy="18" r="2.2" /><path d="M6 8.2v7.6M18 15.8V9a3 3 0 0 0-3-3h-4" /><path d="M13 4l-2 2 2 2" /></>,
  grip: <><circle cx="9" cy="6" r="1" /><circle cx="15" cy="6" r="1" /><circle cx="9" cy="12" r="1" /><circle cx="15" cy="12" r="1" /><circle cx="9" cy="18" r="1" /><circle cx="15" cy="18" r="1" /></>,
};
export function Icon({ name, size = 16, color }: { name: string; size?: number; color?: string }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke={color || 'currentColor'} strokeWidth={1.8} strokeLinecap="round" strokeLinejoin="round" style={{ flex: 'none' }}>
      {paths[name]}
    </svg>
  );
}

/** Makes a row that isn't a button work from the keyboard too. */
export const clickable = (run: () => void) => ({ role: 'button', tabIndex: 0, onClick: run,
  onKeyDown: (e: KeyEvent) => { if (e.target === e.currentTarget && (e.key === 'Enter' || e.key === ' ')) { e.preventDefault(); run(); } } });

// ---------- modal ----------
/** What most people never need, closed until asked for. */
export function More({ title = 'More Options', children }: { title?: string; children: ReactNode }) {
  return <details className="more full"><summary><Icon name="right" size={12} />{title}</summary><div className="body">{children}</div></details>;
}
/** `side`: along the right edge, over the page. `label` names it when the title isn't plain text. */
export function Modal({ title, onClose, children, footer, side, label }: { title: ReactNode; onClose: () => void; children: ReactNode; footer?: ReactNode; side?: boolean; label?: string }) {
  useEffect(() => {
    const k = (e: KeyboardEvent) => e.key === 'Escape' && onClose();
    window.addEventListener('keydown', k);
    return () => window.removeEventListener('keydown', k);
  }, [onClose]);
  // The keyboard stays inside while it is open and goes back to where it was afterwards.
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const before = document.activeElement as HTMLElement | null;
    if (!box.current?.contains(before)) box.current?.focus();
    return () => before?.focus?.();
  }, []);
  const tab = (e: KeyEvent) => {
    if (e.key !== 'Tab' || !box.current) return;
    const all = [...box.current.querySelectorAll<HTMLElement>('a[href],button:not(:disabled),input:not(:disabled),select:not(:disabled),textarea:not(:disabled),[tabindex="0"]')];
    if (!all.length) return;
    const at = document.activeElement;
    if (e.shiftKey && (at === all[0] || at === box.current)) { e.preventDefault(); all[all.length - 1].focus(); }
    else if (!e.shiftKey && at === all[all.length - 1]) { e.preventDefault(); all[0].focus(); }
  };
  return (
    <div className={`modal-back${side ? ' side' : ''}`} onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="modal" ref={box} tabIndex={-1} role="dialog" aria-modal="true" aria-label={label ?? (typeof title === 'string' ? title : undefined)} onKeyDown={tab}>
        <div className="modal-head"><span className="grow">{title}</span><button className="btn ghost icon" aria-label="Close" onClick={onClose}><Icon name="x" /></button></div>
        <div className="modal-body">{children}</div>
        {footer && <div className="modal-foot">{footer}</div>}
      </div>
    </div>
  );
}

// ---------- toasts ----------
type Toast = { id: number; text: string; kind: 'info' | 'error' };
let pushToast: (t: Omit<Toast, 'id'>) => void = () => {};
export function toast(text: string, kind: 'info' | 'error' = 'info') { pushToast({ text, kind }); }
export function Toasts() {
  const [items, setItems] = useState<Toast[]>([]);
  useEffect(() => {
    pushToast = (t) => {
      const id = Math.random();
      setItems((x) => [...x, { ...t, id }]);
      setTimeout(() => setItems((x) => x.filter((i) => i.id !== id)), t.kind === 'error' ? 8000 : 4000);
    };
  }, []);
  return <div className="toast-stack">{items.map((t) => <div key={t.id} className={`toast ${t.kind}`}>{t.text}</div>)}</div>;
}
/** Wrap an async action: shows errors as toasts and an optional success message. */
export async function act<T>(fn: () => Promise<T>, ok?: string): Promise<T | undefined> {
  try { const r = await fn(); if (ok) toast(ok); return r; } catch (e: any) { toast(e.message, 'error'); return undefined; }
}

// ---------- domain bits ----------
export const providerColor = (p: string) => (p === 'claude' ? 'var(--claude)' : p === 'codex' ? 'var(--codex)' : 'var(--fg-3)');

export function ProviderPill({ provider }: { provider: string }) {
  return <span className={`pill ${provider}`}>{provider === 'claude' ? 'Claude' : 'Codex'}</span>;
}

/** five_hour → 5-Hour, seven_day → Week, seven_day_opus → Week (Opus). */
export const usageName = (k: string) => k === 'five_hour' ? '5-Hour' : k === 'seven_day' ? 'Week' : k.startsWith('seven_day_') ? `Week (${cap(k.slice(10))})` : cap(k.replace(/_/g, ' '));
/** claude-opus-5-6 → Opus 5.6, claude-haiku-4-5-20251001 → Haiku 4.5, opus → Opus (Auto Version); others as they are. */
export const modelName = (m: string) => {
  if (/^gpt-/i.test(m)) return 'GPT-' + m.slice(4).split('-').map(cap).join(' ');
  const x = /^claude-([a-z]+)-(\d+)(?:-(\d{1,2}))?(?:-\d{8})?(\[1m\])?$/.exec(m);
  if (x) return `${cap(x[1])} ${x[2]}${x[3] ? '.' + x[3] : ''}${x[4] ? ' (1M)' : ''}`;
  return /^(fable|opus|sonnet|haiku)$/.test(m) ? `${cap(m)} (Auto Version)` : cap(m);
};
export const cap = (s: string) => s.replace(/(^|[\s-])([a-z])/g, (_m, a, b) => a + b.toUpperCase());

export function QuotaBars({ account }: { account: AiAccount }) {
  const entries = Object.entries(account.quota || {});
  if (!entries.length) return <span className="muted small">Usage shows after the first run</span>;
  return (
    <div className="quota">
      {entries.map(([name, w]) => {
        const pct = Math.round(w.utilization * 100);
        const color = pct >= 90 ? 'var(--err)' : pct >= 70 ? 'var(--warn)' : 'var(--ok)';
        return (
          <div key={name} title={w.resetsAt ? `Resets ${new Date(w.resetsAt).toLocaleString()}` : ''}>
            <div className="row small"><span className="dim grow">{usageName(name)}</span><span className="mono">{pct}%</span></div>
            <div className="bar"><div style={{ width: `${Math.min(100, pct)}%`, background: color }} /></div>
          </div>
        );
      })}
    </div>
  );
}

export function AccountStatus({ account }: { account: AiAccount }) {
  if (account.limited) return <span className="pill err" title={account.limited_reason || ''}>Limited · {account.limited_reason}</span>;
  return <span className="pill ok">Available</span>;
}

/** A folder path with a "Browse…" button that opens the system folder picker.
 *  onChange fires on every edit (controlled forms); onCommit fires on blur, Enter or a pick (save-as-you-go fields). */
export function FolderInput({ value, onChange, onCommit, placeholder, style }: {
  value: string; onChange?: (v: string) => void; onCommit?: (v: string) => void; placeholder?: string; style?: CSSProperties;
}) {
  const [v, setV] = useState(value);
  useEffect(() => setV(value), [value]);
  const set = (x: string) => { setV(x); onChange?.(x); };
  const browse = async () => {
    const picked = await openDialog({ directory: true, multiple: false, defaultPath: v || undefined, title: 'Choose a folder' });
    if (typeof picked === 'string' && picked) { set(picked); onCommit?.(picked); }
  };
  return (
    <span className="row" style={{ gap: 6, ...style }}>
      <input className="mono small grow" value={v} placeholder={placeholder ?? 'Folder'} onChange={(e) => set(e.target.value)}
        onBlur={() => v !== value && onCommit?.(v)} onKeyDown={(e) => e.key === 'Enter' && onCommit?.(v)} style={{ minWidth: 0 }} />
      <button type="button" className="btn sm" onClick={browse} title="Choose a folder"><Icon name="folder" size={13} />Browse…</button>
    </span>
  );
}
