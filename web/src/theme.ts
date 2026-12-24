import { getCurrentWindow } from '@tauri-apps/api/window';
import { THEMES } from './themes.data';
export { THEMES };
export type { ThemeInfo } from './themes.data';

/** "Match Windows" follows the system's light / dark setting with these two. */
export const SYSTEM = 'system';
const SYSTEM_LIGHT = 'daylight';
const SYSTEM_DARK = 'graphite-night';
const KEY = 'agentdeck.theme';
const dark = () => window.matchMedia('(prefers-color-scheme: dark)');

export const savedTheme = () => localStorage.getItem(KEY) || 'daylight';

function resolve(id: string) {
  if (id === SYSTEM) return dark().matches ? SYSTEM_DARK : SYSTEM_LIGHT;
  return THEMES.some((t) => t.id === id) ? id : 'daylight';
}

/** Apply a theme now (and remember it locally, so the next start paints in it right away). */
export function applyTheme(id: string) {
  localStorage.setItem(KEY, id);
  const r = resolve(id);
  if (r === 'daylight') delete document.documentElement.dataset.theme;
  else document.documentElement.dataset.theme = r;
  // The Windows title bar follows too (light or dark).
  const kind = THEMES.find((t) => t.id === r)?.kind ?? 'light';
  void getCurrentWindow().setTheme(kind).catch(() => {});
}

/** Called once before the first paint. */
export function initTheme() {
  applyTheme(savedTheme());
  dark().addEventListener('change', () => { if (savedTheme() === SYSTEM) applyTheme(SYSTEM); });
}
