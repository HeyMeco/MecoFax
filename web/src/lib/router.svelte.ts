// Minimal history-API router with guards (for unsaved changes).

type Guard = (to: string) => boolean | Promise<boolean>;

class RouterState {
  path = $state(location.pathname);
  search = $state(location.search);
  query = $derived(new URLSearchParams(this.search));
}

export const router = new RouterState();
const guards = new Set<Guard>();

/** Register a guard; return false from it to block navigation. Returns an unregister function. */
export function beforeNavigate(fn: Guard): () => void {
  guards.add(fn);
  return () => guards.delete(fn);
}

async function allowed(to: string): Promise<boolean> {
  for (const g of guards) {
    if (!(await g(to))) return false;
  }
  return true;
}

function apply() {
  router.path = location.pathname;
  router.search = location.search;
}

export async function navigate(to: string, opts: { replace?: boolean; force?: boolean } = {}) {
  const target = new URL(to, location.origin);
  const full = target.pathname + target.search + target.hash;
  if (full === location.pathname + location.search + location.hash) return;
  if (!opts.force && !(await allowed(full))) return;
  if (opts.replace) history.replaceState(null, '', full);
  else history.pushState(null, '', full);
  apply();
  if (!opts.replace && target.pathname !== router.path) window.scrollTo(0, 0);
}

/** Update query params without a new history entry. */
export function setQuery(params: Record<string, string | null | undefined>, replace = true) {
  const q = new URLSearchParams(location.search);
  for (const [k, v] of Object.entries(params)) {
    if (v === null || v === undefined || v === '') q.delete(k);
    else q.set(k, v);
  }
  const s = q.toString();
  const full = location.pathname + (s ? `?${s}` : '');
  if (replace) history.replaceState(null, '', full);
  else history.pushState(null, '', full);
  apply();
}

let lastPath = location.pathname + location.search;
window.addEventListener('popstate', async () => {
  const to = location.pathname + location.search;
  if (guards.size && !(await allowed(to))) {
    history.pushState(null, '', lastPath);
    return;
  }
  apply();
});
$effect.root(() => {
  $effect(() => {
    lastPath = router.path + router.search;
  });
});

/** Intercept same-origin <a href="/..."> clicks. */
export function installLinkInterceptor() {
  document.addEventListener('click', (e) => {
    if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    const a = (e.target as Element | null)?.closest?.('a');
    if (!a) return;
    const href = a.getAttribute('href');
    if (!href || !href.startsWith('/') || href.startsWith('//') || href.startsWith('/api/')) return;
    if (a.target && a.target !== '_self') return;
    if (a.hasAttribute('download') || a.dataset.native !== undefined) return;
    e.preventDefault();
    navigate(href);
  });
}

/** Matches "/inbox/:id" style patterns. Returns params or null. */
export function match(pattern: string, path: string): Record<string, string> | null {
  const p = pattern.split('/').filter(Boolean);
  const s = path.split('/').filter(Boolean);
  const params: Record<string, string> = {};
  for (let i = 0; i < p.length; i++) {
    const seg = p[i];
    if (seg === '*') return params;
    const optional = seg.endsWith('?');
    const name = optional ? seg.slice(1, -1) : seg.slice(1);
    if (seg.startsWith(':')) {
      if (s[i] === undefined) {
        if (optional) continue;
        return null;
      }
      params[name] = decodeURIComponent(s[i]);
    } else if (seg !== s[i]) return null;
  }
  if (s.length > p.length) return null;
  return params;
}
