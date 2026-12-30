import { useCallback, useEffect, useRef, useState } from 'react';

import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';

/** True only inside the Otium Code desktop window (Tauri). The UI refuses to run anywhere else. */
export const isDesktop = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

export async function api<T = any>(path: string, opts: { method?: string; body?: any } = {}): Promise<T> {
  const method = opts.method || (opts.body !== undefined ? 'POST' : 'GET');
  try {
    return (await invoke('api', { method, path, body: opts.body ?? null })) as T;
  } catch (e: any) {
    throw new Error(typeof e === 'string' ? e : e?.message || String(e));
  }
}
export const post = <T = any>(path: string, body: any = {}) => api<T>(path, { method: 'POST', body });
export const put = <T = any>(path: string, body: any = {}) => api<T>(path, { method: 'PUT', body });
export const del = <T = any>(path: string) => api<T>(path, { method: 'DELETE' });

// ---------- live events (Tauri "bus" events from the Rust backend) ----------
type Listener = (e: any) => void;
const listeners = new Set<Listener>();
export const connected = isDesktop;
if (isDesktop) {
  void listen('bus', (ev) => listeners.forEach((l) => l(ev.payload)));
}

export function useEvents(fn: Listener) {
  const ref = useRef(fn);
  ref.current = fn;
  useEffect(() => {
    const l = (e: any) => ref.current(e);
    listeners.add(l);
    return () => { listeners.delete(l); };
  }, []);
}

/** Fetch `path` and refetch whenever the server invalidates one of `topics` (or the socket reconnects). */
export function useApi<T = any>(path: string | null, topics: string[] = []) {
  const [data, setData] = useState<T | undefined>(undefined);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const reload = useCallback(async () => {
    if (!path) return;
    setLoading(true);
    try { setData(await api<T>(path)); setError(null); } catch (e: any) { setError(e.message); } finally { setLoading(false); }
  }, [path]);
  useEffect(() => { setData(undefined); void reload(); }, [reload]);
  useEvents((e) => {
    if ((e.type === 'invalidate' && topics.includes(e.topic)) || e.type === 'connected') void reload();
  });
  return { data, error, loading, reload, setData };
}

export type CodexInfo = { models: { id: string; name: string; default: boolean; efforts: string[] }[]; skills: { name: string; hint: string }[] };
/** The models and skills Codex offers this account (undefined while asking; empty when it can't say). */
export function useCodex(accountId: string | null | undefined, cwd = '') {
  const [data, setData] = useState<CodexInfo | undefined>();
  useEffect(() => {
    let on = true;
    setData(undefined);
    if (accountId) void api<CodexInfo>(`/codex/${accountId}`, { body: { cwd } }).then((d) => on && setData(d)).catch(() => on && setData({ models: [], skills: [] }));
    return () => { on = false; };
  }, [accountId, cwd]);
  return data;
}

// ---------- shared types ----------
export interface AiAccount {
  id: string; provider: 'claude' | 'codex'; label: string; home_dir: string; auth_mode: string; model: string | null;
  limited: boolean; limited_reason: string | null; limited_until: number | null; has_secret: boolean;
  quota: Record<string, { utilization: number; resetsAt?: number; status?: string }>; quota_at: number | null;
}
export interface AtlassianAccount { id: string; label: string; site_url: string; email: string; account_id: string | null; display_name: string | null; poll_enabled: number; last_poll_at: number | null; last_poll_error: string | null }
export interface GitAccount { id: string; provider: 'bitbucket' | 'github' | 'gitlab' | 'generic'; label: string; base_url: string | null; api_user: string | null; git_user: string; author_name: string | null; author_email: string | null }
export interface Repo { id: string; label: string; git_account_id: string | null; slug: string; clone_url: string | null; local_path: string; base_branch: string; cloned: boolean; cloud_ids: string; jira_match?: string | null }
export interface CloudAccount {
  id: string; provider: 'aws' | 'gcp' | 'azure'; label: string; mode: string; profile_name: string | null; region: string | null;
  account_ref: string | null; environment: string | null; allow_writes: number; has_secret: boolean;
}
export const ids = (s: string | null | undefined): string[] => { try { return s ? JSON.parse(s) : []; } catch { return []; } };
export interface Pipeline {
  id: string; label: string; atlassian_account_id: string | null; repo_id: string | null; ai_chain: string[];
  watch_jira: number; watch_jira_comments: number; watch_confluence: number; watch_pr_comments: number; jql_filter: string | null;
  auto_start: number; permission_mode: 'edits' | 'auto' | 'full'; instructions: string | null; enabled: number;
  model?: string | null; effort?: string | null; repo_ids?: string[]; review_first?: number;
  check_ai?: string | null; codex_model?: string | null; fix_builds?: number; review_status?: string | null; branch_template?: string | null; atl_write?: number;
}
export interface Thread { id: string; title: string; ai_account_id: string | null; cwd: string | null; session_id: string | null; permission_mode: 'edits' | 'auto' | 'full'; status: string; job_id: string | null; updated_at: number; cloud_ids: string;
  model: string | null; codex_model?: string | null; effort: string | null; commands: string | null; active_model: string | null; resume_at?: number | null; resume_note?: string | null }
export interface Message { id: number; thread_id: string; role: string; kind: string; content: any; ai_account_id: string | null; created_at: number }
export interface Job {
  id: string; pipeline_id: string | null; type: string; source_key: string; issue_key: string | null; title: string; url: string | null; status: string;
  position: number; thread_id: string | null; branch: string | null; pr_url: string | null; ai_account_id: string | null; error: string | null;
  created_at: number; started_at: number | null; finished_at: number | null; payload: string;
  priority?: string | null; priority_rank?: number | null; base_branch?: string | null;
  /** What a running job is busy with, e.g. a repo's checks before a push. */
  note?: string | null;
  /** The tool a running job's agent used last. */
  step?: { name: string; input: any } | null;
  /** Unfinished tickets that Jira says block this one. */
  blocked_by?: { key: string; summary: string }[];
  /** Other running tickets that change the same files. */
  overlaps?: { key: string; files: string[] }[];
  /** You started it yourself, beside what was running. */
  start_now?: number;
}
export interface PullRequest {
  key: string; pipeline_id: string | null; project: string | null; issue_key: string; title: string; repo_id: string; repo: string | null; base: string | null; branch: string | null;
  thread_id: string | null; pr_id: string; pr_url: string | null; state: string; comments: number | null; unread: number | null; last_comment_at: string | null;
  last_author: string | null; checked_at: number | null; updated_at: number; approved: boolean; approvers: string | null;
  origin: 'agentdeck' | 'other'; author: string | null; mine: boolean;
  build_state?: 'none' | 'running' | 'passed' | 'failed' | 'stopped' | null; build_url?: string | null; build_name?: string | null; ready?: boolean;
}

export function timeAgo(ms?: number | null) {
  if (!ms) return '';
  const s = Math.round((Date.now() - ms) / 1000);
  if (s < 0) { const f = -s; return f < 3600 ? `in ${Math.round(f / 60)}m` : f < 86400 ? `in ${Math.round(f / 3600)}h` : `in ${Math.round(f / 86400)}d`; }
  if (s < 60) return 'just now';
  if (s < 3600) return `${Math.floor(s / 60)}m ago`;
  if (s < 86400) return `${Math.floor(s / 3600)}h ago`;
  return `${Math.floor(s / 86400)}d ago`;
}
