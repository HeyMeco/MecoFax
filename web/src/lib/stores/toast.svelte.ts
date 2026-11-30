export type ToastKind = 'info' | 'success' | 'error' | 'warning' | 'fax';

export interface ToastAction {
  label: string;
  run: () => void;
}

export interface Toast {
  id: number;
  kind: ToastKind;
  title: string;
  message?: string;
  action?: ToastAction;
  timeout: number;
  href?: string;
}

class ToastState {
  items = $state<Toast[]>([]);
}
export const toasts = new ToastState();
let seq = 1;
const timers = new Map<number, ReturnType<typeof setTimeout>>();

export function toast(t: Omit<Toast, 'id' | 'timeout'> & { timeout?: number }): number {
  const id = seq++;
  const item: Toast = { timeout: t.kind === 'error' ? 8000 : 5000, ...t, id };
  toasts.items = [...toasts.items.slice(-4), item];
  if (item.timeout > 0) timers.set(id, setTimeout(() => dismiss(id), item.timeout));
  return id;
}

export function dismiss(id: number) {
  const tm = timers.get(id);
  if (tm) clearTimeout(tm);
  timers.delete(id);
  toasts.items = toasts.items.filter((t) => t.id !== id);
}

export function pauseToast(id: number) {
  const tm = timers.get(id);
  if (tm) clearTimeout(tm);
  timers.delete(id);
}

export function resumeToast(id: number) {
  if (timers.has(id)) return;
  const item = toasts.items.find((t) => t.id === id);
  if (item && item.timeout > 0) timers.set(id, setTimeout(() => dismiss(id), 2500));
}

/**
 * Runs `commit` after a delay unless the user clicks "Undo". Used for deletes.
 * Returns immediately; `onUndo` restores optimistic UI state.
 */
export function withUndo(opts: { title: string; undoLabel: string; commit: () => Promise<void> | void; onUndo: () => void; delay?: number }) {
  let undone = false;
  const delay = opts.delay ?? 5000;
  const id = toast({
    kind: 'info',
    title: opts.title,
    timeout: delay,
    action: {
      label: opts.undoLabel,
      run: () => {
        undone = true;
        clearTimeout(timer);
        opts.onUndo();
        dismiss(id);
      },
    },
  });
  const timer = setTimeout(() => {
    if (!undone) void opts.commit();
  }, delay);
  // Commit early if the page is closed.
  const flush = () => {
    if (!undone) {
      clearTimeout(timer);
      void opts.commit();
      undone = true;
    }
  };
  window.addEventListener('pagehide', flush, { once: true });
}
