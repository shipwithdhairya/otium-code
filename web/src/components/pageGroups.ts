/** Confluence pages by space, then by the number their titles start with: "03 Track a parcel: Screens" is "Screens" in group 03. */
export type PageHit = { id: string; title: string; space: string };
export type PageGroup = { key: string; num: string; name: string; pages: { id: string; label: string }[] };
export type SpaceGroups = { space: string; groups: PageGroup[] };

const byName = (a: string, b: string) => a.localeCompare(b, undefined, { numeric: true, sensitivity: 'base' });
const OTHER = 'Other Pages';

export function groupPages(list: PageHit[]): SpaceGroups[] {
  const spaces = new Map<string, PageHit[]>();
  for (const p of list) { const s = p.space || OTHER; if (!spaces.has(s)) spaces.set(s, []); spaces.get(s)!.push(p); }
  const out = [...spaces].map(([space, pages]) => {
    const found = new Map<string, PageGroup & { main: { id: string; label: string }[] }>();
    const rest: PageGroup['pages'] = [];
    for (const p of pages) {
      // One or two digits, so a year ("2026 plan") isn't a group; "3.1 Name" isn't either.
      const m = /^\s*(\d{1,2})(?:\s*[.):–-]\s*|\s+)(\D.*)$/.exec(p.title);
      if (!m) { rest.push({ id: p.id, label: p.title }); continue; }
      const at = m[2].search(/:\s/);
      const topic = (at < 0 ? m[2] : m[2].slice(0, at)).trim(), sub = at < 0 ? '' : m[2].slice(at + 1).trim();
      const num = m[1].padStart(2, '0'), key = `${space}|${num}|${topic.toLowerCase()}`;
      if (!found.has(key)) found.set(key, { key, num, name: topic, pages: [], main: [] });
      if (sub) found.get(key)!.pages.push({ id: p.id, label: sub }); else found.get(key)!.main.push({ id: p.id, label: 'Overview' });
    }
    const groups: PageGroup[] = [...found.values()].sort((a, b) => byName(a.num, b.num) || byName(a.name, b.name))
      .map(({ main, ...g }) => ({ ...g, pages: [...main, ...g.pages.sort((a, b) => byName(a.label, b.label))] }));
    // A space without numbers is one group with its own name.
    if (rest.length) groups.push({ key: `${space}|`, num: '', name: groups.length ? OTHER : space, pages: rest.sort((a, b) => byName(a.label, b.label)) });
    return { space, groups };
  });
  const numbered = (s: SpaceGroups) => (s.groups[0].num ? 0 : 1);
  return out.sort((a, b) => numbered(a) - numbered(b) || byName(a.space, b.space));
}
