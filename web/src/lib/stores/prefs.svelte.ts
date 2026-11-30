// Per-browser user preferences (not server settings).
import type { Theme } from '../api/types';

export interface Prefs {
  theme: Theme | null; // null = follow server settings.ui.theme
  inboxSplit: boolean;
  viewerFit: 'width' | 'page';
  notifications: boolean;
  sidebarCollapsed: boolean;
  composeAdvancedOpen: boolean;
  density: 'comfortable' | 'compact';
}

const KEY = 'mecofax.prefs';
const defaults: Prefs = {
  theme: null,
  inboxSplit: true,
  viewerFit: 'width',
  notifications: false,
  sidebarCollapsed: false,
  composeAdvancedOpen: false,
  density: 'comfortable',
};

function load(): Prefs {
  try {
    const raw = localStorage.getItem(KEY);
    if (raw) return { ...defaults, ...JSON.parse(raw) };
  } catch {
    /* ignore */
  }
  return { ...defaults };
}

export const prefs = $state<Prefs>(load());

$effect.root(() => {
  $effect(() => {
    const snapshot = JSON.stringify(prefs);
    try {
      localStorage.setItem(KEY, snapshot);
    } catch {
      /* ignore */
    }
  });
});
