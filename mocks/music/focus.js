// Tempo: focus and scroll preservation across re-renders. Captured before a
// render, restored after it, so typing and scrolling survive server actions.

// Builds a best-effort unique CSS path for an element, used to restore focus
// on elements that have no data-focus-key (like row buttons).
function cssPath(el) {
  const parts = [];
  while (el instanceof Element && parts.length < 14) {
    if (el.id) {
      parts.unshift(`#${CSS.escape(el.id)}`);
      break;
    }
    let sel = el.tagName.toLowerCase();
    for (const key of ["action", "track-id", "playlist-id", "focus-key"]) {
      const value = el.dataset[key];
      if (value) sel += `[data-${CSS.escape(key)}="${CSS.escape(value)}"]`;
    }
    const parent = el.parentElement;
    if (parent) {
      const same = [...parent.children].filter((c) => c.tagName === el.tagName);
      if (same.length > 1) sel += `:nth-of-type(${same.indexOf(el) + 1})`;
    }
    parts.unshift(sel);
    el = parent;
  }
  return parts.join(" > ");
}

export function captureUi() {
  const active = document.activeElement;
  const focus =
    active?.dataset?.focusKey != null
      ? { type: "key", value: active.dataset.focusKey }
      : active instanceof Element && active !== document.body
        ? { type: "path", value: cssPath(active) }
        : null;
  const isText =
    active instanceof HTMLInputElement || active instanceof HTMLTextAreaElement;
  const caret = isText ? active.selectionStart : null;
  const scrolls = new Map();
  for (const el of document.querySelectorAll("[data-scroll]")) {
    scrolls.set(el.dataset.scroll, el.scrollTop);
  }
  return { focus, caret, scrolls };
}

export function restoreUi(saved, skipScroll = []) {
  for (const el of document.querySelectorAll("[data-scroll]")) {
    const key = el.dataset.scroll;
    if (skipScroll.includes(key)) el.scrollTop = 0;
    else if (saved.scrolls.has(key)) el.scrollTop = saved.scrolls.get(key);
  }
  if (!saved.focus) return;
  const el =
    saved.focus.type === "key"
      ? document.querySelector(`[data-focus-key="${CSS.escape(saved.focus.value)}"]`)
      : document.querySelector(saved.focus.value);
  if (el) {
    el.focus();
    if (saved.caret !== null && el.setSelectionRange) {
      el.setSelectionRange(saved.caret, saved.caret);
    }
  }
}