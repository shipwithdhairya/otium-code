import { createRoot } from 'react-dom/client';
import { openUrl } from '@tauri-apps/plugin-opener';
import { openInApp, maybeAtlassian, accountFor } from './atlassianLinks';
import '@xyflow/react/dist/style.css';
import '@fontsource/inter-tight/400.css';
import '@fontsource/inter-tight/500.css';
import '@fontsource/inter-tight/600.css';
import '@fontsource/inter-tight/700.css';
import '@fontsource/newsreader/400.css';
import '@fontsource/newsreader/400-italic.css';
import '@fontsource/newsreader/600.css';
import '@fontsource/jetbrains-mono/400.css';
import '@fontsource/jetbrains-mono/500.css';
import './styles.css';
import './themes.css';
import { initTheme } from './theme';
import App from './App';
import { isDesktop } from './api';

function DesktopOnly() {
  return (
    <div style={{ height: '100%', display: 'grid', placeItems: 'center', textAlign: 'center', padding: 40 }}>
      <div>
        <h2 style={{ marginBottom: 8 }}>Otium Code is a desktop app</h2>
        <p className="muted">Open it from the Otium Code application. It doesn't run in a web browser.</p>
      </div>
    </div>
  );
}

if (isDesktop) {
  // Links to Jira, PRs, docs etc. open in the system browser, not inside the app window.
  document.addEventListener('click', (e) => {
    const a = (e.target as HTMLElement | null)?.closest?.('a[href]') as HTMLAnchorElement | null;
    if (!a) return;
    const href = a.getAttribute('href') || '';
    // Jira tickets and Confluence pages linked from inside a ticket, page, comment or chat open in the app.
    const content = a.closest('.rendered') as HTMLElement | null;
    if (content && !a.hasAttribute('data-external') && (maybeAtlassian(href) || (href.startsWith('/') && !href.startsWith('//')))) {
      e.preventDefault();
      const view = a.closest('[data-view]')?.getAttribute('data-view');
      void openInApp(href, content.dataset.acc, view).then((ok) => {
        if (ok) return;
        if (/^https?:/i.test(href)) void openUrl(href);
        else void accountFor(href, content.dataset.acc).then((acc) => acc && openUrl(acc.site_url.replace(/\/$/, '') + href));
      });
      return;
    }
    if (/^(https?:|mailto:)/i.test(href)) { e.preventDefault(); void openUrl(href); }
  });
}

initTheme();
createRoot(document.getElementById('root')!).render(isDesktop ? <App /> : <DesktopOnly />);
