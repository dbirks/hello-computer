// Modal dialogs and the toast. One dialog at a time; everything lives under
// #dialog-root so a re-render of the page can never wipe them mid-flow.

const DIALOG_ROOT = "dialog-root";
const TOAST_ROOT = "toast-root";

function button(label, className, dataLabel) {
  const b = document.createElement("button");
  b.type = "button";
  b.className = className;
  b.textContent = label;
  b.dataset.label = dataLabel ?? label;
  return b;
}

function mount(card) {
  const overlay = document.createElement("div");
  overlay.className = "overlay";
  overlay.append(card);
  document.getElementById(DIALOG_ROOT).replaceChildren(overlay);
  return overlay;
}

// Returns a promise: true when confirmed, false when cancelled (button, Esc or
// clicking the backdrop). Used for "Send without a subject?" and "Move to Trash?".
export function confirmDialog({ title, message, confirmLabel, cancelLabel = "Cancel" }) {
  return new Promise((resolve) => {
    const card = document.createElement("div");
    card.className = "dialog";
    card.setAttribute("role", "alertdialog");
    card.setAttribute("aria-modal", "true");

    const h = document.createElement("h2");
    h.textContent = title;
    card.append(h);
    if (message) {
      const p = document.createElement("p");
      p.textContent = message;
      card.append(p);
    }

    const row = document.createElement("div");
    row.className = "dialog-buttons";
    const cancel = button(cancelLabel, "cancel");
    const confirm = button(confirmLabel, "confirm");
    row.append(cancel, confirm);
    card.append(row);

    const overlay = mount(card);
    function finish(result) {
      document.removeEventListener("keydown", onKey, true);
      resolve(result);
      document.getElementById(DIALOG_ROOT).replaceChildren();
    }
    function onKey(e) {
      if (e.key === "Escape") {
        e.stopPropagation();
        finish(false);
      }
    }
    document.addEventListener("keydown", onKey, true);
    overlay.addEventListener("mousedown", (e) => {
      if (e.target === overlay) finish(false);
    });
    cancel.addEventListener("click", () => finish(false));
    confirm.addEventListener("click", () => finish(true));
    confirm.focus();
  });
}

// The "What's new" dialog shown on load when the server state has popup:true.
export function whatNewDialog(onDismiss) {
  const card = document.createElement("div");
  card.className = "dialog whats-new";
  card.setAttribute("role", "dialog");
  card.setAttribute("aria-modal", "true");

  const head = document.createElement("div");
  head.className = "whats-new-head";
  const h = document.createElement("h2");
  h.textContent = "What's new";
  const close = button("", "icon-button", "Close what's new dialog");
  close.innerHTML = closeIcon();
  close.setAttribute("aria-label", "Close what's new dialog");
  head.append(h, close);

  const list = document.createElement("ul");
  for (const item of [
    "Threads now stay collapsed until you open them.",
    "Faster search across every folder.",
    "Archive and delete icons on every message row.",
  ]) {
    const li = document.createElement("li");
    li.textContent = item;
    list.append(li);
  }

  const row = document.createElement("div");
  row.className = "dialog-buttons";
  const gotIt = button("Got it", "confirm", "Got it button");
  row.append(gotIt);

  card.append(head, list, row);
  const overlay = mount(card);

  function dismiss() {
    document.removeEventListener("keydown", onKey, true);
    document.getElementById(DIALOG_ROOT).replaceChildren();
    onDismiss();
  }
  function onKey(e) {
    if (e.key === "Escape") dismiss();
  }
  document.addEventListener("keydown", onKey, true);
  overlay.addEventListener("mousedown", (e) => {
    if (e.target === overlay) dismiss();
  });
  close.addEventListener("click", dismiss);
  gotIt.addEventListener("click", dismiss);
  gotIt.focus();
}

function closeIcon() {
  return '<svg viewBox="0 0 24 24" width="18" height="18" fill="currentColor" aria-hidden="true"><path d="M19 6.41 17.59 5 12 10.59 6.41 5 5 6.41 10.59 12 5 17.59 6.41 19 12 13.41 17.59 19 19 17.59 13.41 12z"/></svg>';
}

// A short-lived confirmation at the bottom of the screen. 3 seconds, per spec.
// Only one toast at a time, and its label carries the text, so labels stay
// unique even when actions happen in quick succession.
export function toast(text) {
  const root = document.getElementById(TOAST_ROOT);
  root.replaceChildren();
  const el = document.createElement("div");
  el.className = "toast";
  el.setAttribute("data-label", `Toast: ${text}`);
  el.textContent = text;
  root.append(el);
  setTimeout(() => el.remove(), 3000);
}