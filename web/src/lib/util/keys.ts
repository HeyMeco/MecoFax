/** True when a keyboard event target is a text-entry element (shortcuts must not fire there). */
export function isTypingTarget(t: EventTarget | null): boolean {
  const el = t as HTMLElement | null;
  if (!el || !el.tagName) return false;
  const tag = el.tagName;
  if (tag === 'TEXTAREA' || tag === 'SELECT') return true;
  if (tag === 'INPUT') {
    const type = (el as HTMLInputElement).type;
    return !['checkbox', 'radio', 'button', 'submit', 'range'].includes(type);
  }
  return el.isContentEditable;
}

/** Debounce helper returning a function with .flush() and .cancel(). */
export function debounce<A extends unknown[]>(fn: (...a: A) => void, ms: number) {
  let timer: ReturnType<typeof setTimeout> | null = null;
  let lastArgs: A | null = null;
  const d = (...a: A) => {
    lastArgs = a;
    if (timer) clearTimeout(timer);
    timer = setTimeout(() => {
      timer = null;
      const args = lastArgs!;
      lastArgs = null;
      fn(...args);
    }, ms);
  };
  d.flush = () => {
    if (timer) {
      clearTimeout(timer);
      timer = null;
      const args = lastArgs!;
      lastArgs = null;
      fn(...args);
    }
  };
  d.cancel = () => {
    if (timer) clearTimeout(timer);
    timer = null;
    lastArgs = null;
  };
  d.pending = () => timer !== null;
  return d;
}
