/** The threads open side by side on the Threads page: their ids are the page's address, chat/<id>/<id>. */
export const MAX_PANES = 4;
let open: string[] = [];
let focus = '';
/** Kept as shown, so that coming back to Threads brings the same threads back. */
export const shown = (ids: string[], at: string) => { open = ids; focus = at; };

/** Where a thread opens: in the pane in use when several are open, else alone. No id: what was open side by side. */
export function place(id?: string): string | undefined {
  if (open.length < 2) return id;
  if (!id) return open.join('/');
  if (open.includes(id)) { focus = id; window.dispatchEvent(new CustomEvent('agentdeck:pane', { detail: id })); return open.join('/'); }
  return /^#\/?chat(\/|$)/.test(location.hash) ? open.map((x) => (x === focus ? id : x)).join('/') : id;
}
export const focused = () => focus;
