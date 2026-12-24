// Search, filters and pagination shared by every list in the app.
import { useEffect, useMemo, useState, type ReactNode } from 'react';
import { Icon } from './ui';

export type FilterDef<T> = { key: string; label: string; options: { value: string; label: string }[]; match: (row: T, value: string) => boolean };

/** Distinct values of a field as filter options, sorted, with nulls dropped. */
export function optionsOf<T>(rows: T[] | undefined, get: (r: T) => string | null | undefined, label: (v: string) => string = (v) => v) {
  const vals = [...new Set((rows ?? []).map(get).filter((v): v is string => !!v))].sort((a, b) => a.localeCompare(b));
  return vals.map((v) => ({ value: v, label: label(v) }));
}

/** Local search + filters + paging over rows already loaded. `text` gives the searchable text of a row. */
export function useTable<T>(rows: T[] | undefined, opts: { text: (r: T) => string; filters?: FilterDef<T>[]; pageSize?: number; id?: string }) {
  const [q, setQ] = useState('');
  const [values, setValues] = useState<Record<string, string>>({});
  const [page, setPage] = useState(0);
  const size = opts.pageSize ?? 20;
  const filters = opts.filters ?? [];
  const filtered = useMemo(() => {
    const words = q.toLowerCase().split(/\s+/).filter(Boolean);
    return (rows ?? []).filter((r) => {
      for (const f of filters) { const v = values[f.key]; if (v && !f.match(r, v)) return false; }
      if (!words.length) return true;
      const t = opts.text(r).toLowerCase();
      return words.every((w) => t.includes(w));
    });
  }, [rows, q, values, filters.map((f) => f.key + f.options.length).join()]);
  const pages = Math.max(1, Math.ceil(filtered.length / size));
  useEffect(() => setPage(0), [q, JSON.stringify(values), opts.id]);
  useEffect(() => { if (page > pages - 1) setPage(pages - 1); }, [pages]);
  const active = !!q || Object.values(values).some(Boolean);
  return {
    q, setQ, values, setValue: (k: string, v: string) => setValues((x) => ({ ...x, [k]: v })), clear: () => { setQ(''); setValues({}); },
    filters, page, setPage, pages, size, active,
    all: rows ?? [], filtered, rows: filtered.slice(page * size, page * size + size), offset: page * size,
  };
}

/** The search box and filter menus above a list. */
export function TableBar({ q, setQ, placeholder = 'Search', filters = [], values = {}, setValue, active, clear, children, compact, total }: {
  q: string; setQ: (v: string) => void; placeholder?: string; filters?: { key: string; label: string; options: { value: string; label: string }[] }[];
  values?: Record<string, string>; setValue?: (k: string, v: string) => void; active?: boolean; clear?: () => void; children?: ReactNode; compact?: boolean; total?: number;
}) {
  // A handful of rows needs no search, and a menu with one choice is no choice.
  if (total != null && total <= 5 && !active) return children ? <>{children}</> : null;
  filters = filters.filter((f) => f.options.length > 1 || values[f.key]);
  return (
    <div className={`table-bar ${compact ? 'compact' : ''}`}>
      <label className="tb-search">
        <Icon name="search" size={13} />
        <input value={q} onChange={(e) => setQ(e.target.value)} placeholder={placeholder} aria-label={placeholder} onKeyDown={(e) => e.key === 'Escape' && setQ('')} />
        {q && <button className="tb-x" aria-label="Clear search" onClick={() => setQ('')}><Icon name="x" size={11} /></button>}
      </label>
      {filters.map((f) => (
        <select key={f.key} className={`tb-filter ${values[f.key] ? 'on' : ''}`} aria-label={f.label} value={values[f.key] ?? ''} onChange={(e) => setValue?.(f.key, e.target.value)}>
          <option value="">{`All ${f.label}`}</option>
          {f.options.map((o) => <option key={o.value} value={o.value}>{o.label}</option>)}
        </select>
      ))}
      {children}
      {active && clear && <button className="btn ghost sm" onClick={clear}>Clear Filters</button>}
    </div>
  );
}

/** "21–40 of 132" with Previous / Next. `total` may be unknown (Jira gives only a next-page token): pass hasNext instead. */
export function Pager({ page, size, total, shown, setPage, hasNext, loading }: {
  page: number; size: number; total?: number | null; shown: number; setPage: (p: number) => void; hasNext?: boolean; loading?: boolean;
}) {
  const from = shown ? page * size + 1 : 0;
  const to = page * size + shown;
  const next = hasNext ?? (total != null && to < total);
  if (page === 0 && !next) return null; // nothing to page through
  const pages = total != null ? Math.max(1, Math.ceil(total / size)) : null;
  return (
    <div className="pager">
      <span className="muted small">{from}–{to}{total != null ? ` of ${total}` : ''}</span>
      <span className="grow" />
      {loading && <span className="spinner" />}
      {page > 1 && <button className="btn sm ghost" disabled={loading} onClick={() => setPage(0)}>First</button>}
      <button className="btn sm" disabled={page === 0 || loading} onClick={() => setPage(page - 1)}>Previous</button>
      <span className="small muted">Page {page + 1}{pages ? ` of ${pages}` : ''}</span>
      <button className="btn sm" disabled={!next || loading} onClick={() => setPage(page + 1)}>Next</button>
    </div>
  );
}

/** "No matches" line shown when filters hide every row. */
export function NoMatches({ clear }: { clear?: () => void }) {
  return <div className="empty small" style={{ padding: 16 }}>No matches. {clear && <a href="#" onClick={(e) => { e.preventDefault(); clear(); }}>Clear filters</a>}</div>;
}
