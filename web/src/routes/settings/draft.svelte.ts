// Shared, editable copy of the server settings with dirty tracking and partial saves.
import { app, patchSettings } from '../../lib/stores/app.svelte';
import type { DeepPartial, Settings } from '../../lib/api/types';
import { fieldErrors, errorText } from '../../lib/domain';
import { toast } from '../../lib/stores/toast.svelte';
import { t } from '../../lib/i18n/index.svelte';

export function clone<T>(v: T): T {
  return JSON.parse(JSON.stringify(v));
}

function isObj(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

/** Returns the parts of `b` that differ from `a` (deep partial), or undefined if equal. */
export function diff(a: unknown, b: unknown): unknown {
  if (isObj(a) && isObj(b)) {
    const out: Record<string, unknown> = {};
    for (const k of Object.keys(b)) {
      const d = diff(a[k], b[k]);
      if (d !== undefined) out[k] = d;
    }
    return Object.keys(out).length ? out : undefined;
  }
  if (b === undefined) return undefined;
  return JSON.stringify(a) === JSON.stringify(b) ? undefined : b;
}

class SettingsDraft {
  draft = $state<Settings | null>(null);
  serverErrors = $state<Record<string, string>>({});
  /** Client-side validation errors keyed by dotted path. */
  clientErrors = $state<Record<string, string>>({});
  saving = $state(false);
  patch = $derived(this.draft && app.settings ? (diff(app.settings, this.draft) as DeepPartial<Settings> | undefined) : undefined);
  dirty = $derived(!!this.patch);
  hasClientErrors = $derived(Object.values(this.clientErrors).some(Boolean));

  reset() {
    this.draft = app.settings ? clone(app.settings) : null;
    this.serverErrors = {};
    this.clientErrors = {};
  }

  error(path: string): string | null {
    return this.clientErrors[path] || this.serverErrors[path] || this.serverErrors[path.split('.').pop() ?? ''] || null;
  }

  setClientError(path: string, msg: string | null) {
    if ((this.clientErrors[path] ?? null) === msg) return;
    const next = { ...this.clientErrors };
    if (msg) next[path] = msg;
    else delete next[path];
    this.clientErrors = next;
  }

  async save(): Promise<boolean> {
    if (!this.patch || this.hasClientErrors) return false;
    this.saving = true;
    this.serverErrors = {};
    try {
      await patchSettings(this.patch);
      this.reset();
      toast({ kind: 'success', title: t('set.savedToast') });
      return true;
    } catch (e) {
      this.serverErrors = fieldErrors(e);
      toast({ kind: 'error', title: t('set.saveFailed'), message: errorText(e) });
      return false;
    } finally {
      this.saving = false;
    }
  }
}

export const sd = new SettingsDraft();
