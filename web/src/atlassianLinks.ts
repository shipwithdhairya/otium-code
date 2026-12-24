// Recognises Jira and Confluence links so they open inside Otium Code instead of the browser.
import { api, post, type AtlassianAccount } from './api';

export type AtlTarget = { kind: 'jira'; key: string } | { kind: 'confluence'; pageId: string } | { kind: 'short'; href: string };

let accounts: Promise<AtlassianAccount[]> | null = null;
export const atlassianAccounts = (fresh = false) => {
  if (!accounts || fresh) accounts = api<AtlassianAccount[]>('/atlassian').catch(() => { accounts = null; return []; });
  return accounts;
};

const host = (u: string) => { try { return new URL(u).host.toLowerCase(); } catch { return ''; } };

/** What a link points to, if it is a Jira ticket or a Confluence page/blog post. `href` may be absolute or site-relative. */
export function parseTarget(href: string): AtlTarget | null {
  let u: URL;
  try { u = new URL(href, 'https://site.invalid'); } catch { return null; }
  const p = decodeURIComponent(u.pathname);
  let m = /^\/browse\/([A-Z][A-Z0-9_]+-\d+)\/?$/i.exec(p);
  if (m) return { kind: 'jira', key: m[1].toUpperCase() };
  const sel = u.searchParams.get('selectedIssue');
  if (sel && /^[A-Z][A-Z0-9_]+-\d+$/i.test(sel) && /^\/jira\//.test(p)) return { kind: 'jira', key: sel.toUpperCase() };
  m = /^\/wiki\/spaces\/[^/]+\/(?:pages|blog)\/(?:edit-v2\/|edit\/)?(?:\d{4}\/\d{2}\/\d{2}\/)?(\d+)(?:\/|$)/.exec(p);
  if (m) return { kind: 'confluence', pageId: m[1] };
  const pid = u.searchParams.get('pageId');
  if (pid && /^\d+$/.test(pid) && /^\/wiki\//.test(p)) return { kind: 'confluence', pageId: pid };
  if (/^\/wiki\/x\/[\w-]+/.test(p)) return { kind: 'short', href: u.pathname };
  return null;
}

/** The connected account a link belongs to: by host, or `fallback` for site-relative links. */
export async function accountFor(href: string, fallback?: string | null) {
  const list = await atlassianAccounts();
  if (/^https?:/i.test(href)) return list.find((a) => host(a.site_url) === host(href)) ?? null;
  return list.find((a) => a.id === fallback) ?? list[0] ?? null;
}

/** Opens a Jira/Confluence link inside the app. Returns false if it isn't one of your sites' tickets or pages. */
/** `from` is the ticket/page the link sits in: the current history entry is set to it first, so Back returns there. */
export async function openInApp(href: string, fallbackAcc?: string | null, from?: string | null): Promise<boolean> {
  let t = parseTarget(href);
  if (!t) return false;
  const acc = await accountFor(href, fallbackAcc);
  if (!acc) return false;
  if (t.kind === 'short') {
    try { const r = await post<{ url: string }>(`/atlassian/${acc.id}/resolve`, { url: t.href }); t = parseTarget(r.url); } catch { t = null; }
    if (!t || t.kind === 'short') return false;
  }
  if (from) history.replaceState(null, '', `#/atlassian/${from}`);
  location.hash = t.kind === 'jira' ? `/atlassian/${acc.id}/jira/${t.key}` : `/atlassian/${acc.id}/confluence/${t.pageId}`;
  return true;
}

/** True for links that might be Atlassian ones worth checking (keeps the click handler synchronous for the rest). */
export const maybeAtlassian = (href: string) => /^\/(wiki|browse|jira)\//.test(href) || /^https?:\/\/[^/]+\/(wiki|browse|jira)\//i.test(href);
