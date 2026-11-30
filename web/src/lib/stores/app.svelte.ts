import { api, ApiError, onUnauthorized } from '../api/client';
import type { AuthState, DeepPartial, NumberWithAccount, Settings, User } from '../api/types';
import { resolveLang } from '../i18n/index.svelte';
import { prefs } from './prefs.svelte';

class AppState {
  auth = $state<AuthState | null>(null);
  authError = $state<string | null>(null);
  settings = $state<Settings | null>(null);
  managed = $state<string[]>([]);
  numbers = $state<NumberWithAccount[]>([]);
  /** Set when an API call returned 401 while we thought we were logged in. */
  sessionExpired = $state(false);

  user = $derived<User | null>(this.auth?.user ?? null);
  isAdmin = $derived(this.auth?.user?.role === 'admin' || (this.auth ? !this.auth.require_login && !this.auth.user : false));
  ready = $derived(!!this.auth);
  needsSetup = $derived(!!this.auth?.setup_required);
  needsLogin = $derived(!!this.auth && !this.auth.setup_required && this.auth.require_login && !this.auth.authenticated);
  canUseApp = $derived(!!this.auth && !this.auth.setup_required && (!this.auth.require_login || this.auth.authenticated));
  theme = $derived(prefs.theme ?? this.settings?.ui.theme ?? 'system');
}

export const app = new AppState();

onUnauthorized((code) => {
  if (code === 'setup_required') {
    void loadAuth();
    return;
  }
  if (app.auth?.require_login) {
    app.sessionExpired = true;
    app.auth = { ...app.auth, authenticated: false, user: null };
  }
});

export async function loadAuth() {
  try {
    app.auth = await api.get<AuthState>('/auth/state');
    app.authError = null;
  } catch (e) {
    app.authError = e instanceof ApiError ? e.code : 'network';
  }
  resolveLang(app.auth?.user?.language, null);
}

export async function loadSettings() {
  const [s, m] = await Promise.all([
    api.get<Settings>('/settings'),
    api.get<{ paths: string[] }>('/settings/managed').catch(() => ({ paths: [] })),
  ]);
  app.settings = s;
  app.managed = m.paths;
  resolveLang(app.auth?.user?.language, s.general.language);
}

export async function loadNumbers() {
  try {
    const r = await api.get<NumberWithAccount[] | { items: NumberWithAccount[] }>('/numbers');
    app.numbers = Array.isArray(r) ? r : r.items;
  } catch {
    app.numbers = [];
  }
}

export async function patchSettings(patch: DeepPartial<Settings>): Promise<Settings> {
  const s = await api.patch<Settings>('/settings', patch);
  app.settings = s;
  return s;
}

export function isManaged(path: string): boolean {
  return app.managed.some((p) => p === path || path.startsWith(p + '.'));
}

export async function logout() {
  try {
    await api.post('/auth/logout');
  } catch {
    /* ignore */
  }
  await loadAuth();
}
