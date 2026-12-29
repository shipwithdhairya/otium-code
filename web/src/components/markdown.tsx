import { useMemo } from 'react';
import { Marked } from 'marked';
import DOMPurify from 'dompurify';

const esc = (t: string) => t.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');

/** One markdown setup for the whole app: line breaks are kept, and text that merely looks like HTML stays visible. */
const marked = new Marked({
  gfm: true,
  breaks: true,
  tokenizer: {
    // Windows paths: "C:\Users\me\.claude" and "\\server" keep their backslashes.
    escape(src) { return /^\\[.\\]/.test(src) ? undefined : false; },
  },
  renderer: {
    html({ text }) {
      if (/^\s*<!--[\s\S]*-->\s*$/.test(text)) return '';
      return /^<br\s*\/?>$/i.test(text.trim()) ? '<br>' : esc(text);
    },
    // Pictures in comments are links: they often need a sign-in, and loading them would tell their host you looked.
    image({ href, text }) { return `<a href="${esc(href)}">${esc(text || 'Image')}</a>`; },
  },
});

/**
 * Comments quoted in a list ("• Name: …") may be cut inside **bold**, `code` or a code block. Close it where the
 * comment ends, so it neither shows its markers nor runs on into the next comment.
 */
function closeCuts(text: string) {
  const lines = text.split('\n');
  let fence = false;
  return lines.map((line, i) => {
    if (/^\s*(• .*?: )?```/.test(line)) {
      fence = !fence;
      if (!fence) return line; // the end of a code block is complete as it is
    }
    const last = i === lines.length - 1;
    if (!last && !lines[i + 1].startsWith('• ')) return line;
    if (fence) { fence = false; return last ? line : `${line}\n\`\`\`\n`; }
    const [, body, dots] = /^([\s\S]*?)(\s*…?\s*)$/.exec(line)!;
    let l = body;
    if ((l.match(/`/g) ?? []).length % 2) l = l.endsWith('`') ? l.slice(0, -1) : `${l}\``;
    const bare = l.replace(/`[^`]*`/g, '`');
    if ((bare.match(/\*\*/g) ?? []).length % 2) {
      if (/\s\*\*$/.test(l)) l = l.slice(0, -2);
      else if (/(^|[\s(])\*\*(?=\S)(?!.*\*\*)/.test(bare)) l += '**';
    }
    return l + dots;
  }).join('\n');
}

export const mdHtml = (text: string) => DOMPurify.sanitize(marked.parse(closeCuts(text || ''), { async: false }) as string);

/** Markdown text as formatted content. `className` sets the place's own font and size. */
export function Markdown({ text, className = '' }: { text?: string | null; className?: string }) {
  const html = useMemo(() => mdHtml(text ?? ''), [text]);
  return <div className={`md ${className}`} dangerouslySetInnerHTML={{ __html: html }} />;
}

const LANGS = 'bash|c|cpp|cs|csharp|css|diff|dockerfile|go|graphql|html|java|javascript|js|json|jsx|kotlin|php|powershell|python|py|ruby|rust|rs|scss|sh|shell|sql|suggestion|swift|text|toml|ts|tsx|typescript|vue|xml|yaml|yml';

/**
 * Whether formatting would hide some of the text: HTML comments, link addresses, titles, extra table cells…
 * Such text is shown as it was written where the reader decides what an agent gets.
 */
export function hidesText(text: string) {
  const words = (t: string) => t.match(/[\p{L}\p{N}]+/gu) ?? [];
  const seen = new Map<string, number>();
  const d = new DOMParser().parseFromString(mdHtml(text).replace(/<br\s*\/?>/gi, ' '), 'text/html');
  for (const w of words(d.body.textContent ?? '')) seen.set(w, (seen.get(w) ?? 0) + 1);
  // The number of a list item and the language of a code block aren't text. Any other word after ``` is.
  const raw = text.replace(/^(\s*)\d{1,3}[.)](?=\s)/gm, '$1').replace(new RegExp('^([ \\t]*(?:```|~~~))(?:' + LANGS + ')[ \\t]*$', 'gim'), '$1');
  return words(raw).some((w) => { const n = seen.get(w) ?? 0; seen.set(w, n - 1); return n < 1; });
}

/** Markdown as one plain line, for toasts and Windows notifications. */
export function plainText(text: string) {
  const d = new DOMParser().parseFromString(mdHtml(text), 'text/html');
  return (d.body.textContent ?? '').replace(/\s+/g, ' ').trim();
}

const RAW_INLINE = /\*\*\S|`[^`\n]+`|~~\S|(^|\s)\*[^\s*]|\]\(https?:/;
const RAW_BLOCK = /^\s*(#{1,6}|[-*]|\d+[.)])\s+/;

/**
 * Jira / Confluence HTML in which someone's markdown was stored as plain text: format the leftover markers
 * (**bold**, `code`, "- " lines, "# " headings). Real formatting, code and links are left alone.
 */
export function formatLeftovers(html: string): string {
  if (!RAW_INLINE.test(html) && !/(^|>|\n)\s*(#{1,6}|[-*]|\d+[.)])\s/.test(html)) return html;
  const doc = new DOMParser().parseFromString(html, 'text/html');
  // Paragraphs made of lines: turn "- " / "1. " / "# " lines into lists and headings.
  doc.body.querySelectorAll('p').forEach((p) => {
    const lines: Node[][] = [[]];
    p.childNodes.forEach((n) => { if (n.nodeName === 'BR') lines.push([]); else lines[lines.length - 1].push(n); });
    const mark = (l: Node[]) => { const t = l.find((n) => (n.textContent ?? '').trim()); return t?.nodeType === Node.TEXT_NODE ? RAW_BLOCK.exec(t.textContent!)?.[1] : undefined; };
    if (!lines.some(mark)) return;
    const out: HTMLElement[] = [];
    let plain = false; // the last block is a paragraph that following plain lines join
    for (const l of lines) {
      const m = mark(l);
      if (m) { const t = l.find((n) => (n.textContent ?? '').trim())!; t.textContent = t.textContent!.replace(RAW_BLOCK, ''); }
      if (m && !m.startsWith('#')) {
        const tag = /\d/.test(m) ? 'OL' : 'UL';
        let list = out[out.length - 1];
        if (list?.tagName !== tag) { list = doc.createElement(tag); if (tag === 'OL') list.setAttribute('start', String(parseInt(m, 10))); out.push(list); }
        const li = doc.createElement('li'); li.append(...l); list.append(li); plain = false;
      } else if (m) { const h = doc.createElement(`h${Math.max(3, m.length)}`); h.append(...l); out.push(h); plain = false; }
      else if (plain) { const q = out[out.length - 1]; q.append(doc.createElement('br'), ...l); }
      else if (l.some((n) => (n.textContent ?? '').trim() || n.nodeType === Node.ELEMENT_NODE)) { const q = doc.createElement('p'); q.append(...l); out.push(q); plain = true; }
    }
    p.replaceWith(...out);
  });
  // Markers inside the remaining text.
  const walk = doc.createTreeWalker(doc.body, NodeFilter.SHOW_TEXT);
  const texts: Text[] = [];
  while (walk.nextNode()) { const t = walk.currentNode as Text; if (RAW_INLINE.test(t.data) && !t.parentElement?.closest('pre, code, tt, a')) texts.push(t); }
  for (const t of texts) {
    const [, before, body, after] = /^(\s*)([\s\S]*?)(\s*)$/.exec(t.data)!;
    const tpl = doc.createElement('template');
    tpl.innerHTML = DOMPurify.sanitize(marked.parseInline(body, { async: false }) as string);
    t.replaceWith(before, tpl.content, after);
  }
  return doc.body.innerHTML;
}
