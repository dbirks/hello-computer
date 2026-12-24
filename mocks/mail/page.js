// Mail page: loads the view from the server, renders it, and turns every
// meaningful click into a POST api/action. Routing (which folder, which
// message is open) lives in location.hash so Back works. Search text, hover,
// checkboxes and the compose window stay page-only.

import { initCompose, openCompose, closeCompose } from "./compose.js";
import { confirmDialog, whatNewDialog, toast } from "./dialogs.js";
import { FOLDER_NAMES, esc, formatDate } from "./format.js";
import { listHtml, messageHtml, sentDetailHtml } from "./views.js";

let state = null;
let search = "";
let lastFolder = "inbox";
let slowTimer = null; // pending render of the slow demo option
const checked = new Set(); // message ids whose row checkbox is ticked (page-only)

const $ = (id) => document.getElementById(id);
const viewEl = $("view");

async function api(method, url, body) {
  const res = await fetch(url, {
    method,
    headers: body ? { "content-type": "application/json" } : undefined,
    body: body ? JSON.stringify(body) : undefined,
  });
  if (!res.ok) throw new Error(`${method} ${url} failed: ${res.status}`);
  return res.json();
}

async function dispatch(action) {
  state = await api("POST", "api/action", action);
  renderView();
}

function route() {
  const [section, id] = location.hash.replace(/^#\/?/, "").split("/");
  if (section === "message" && id) return { kind: "message", id };
  if (section === "sent" && id) return { kind: "sent", id: Number(id) };
  if (section in FOLDER_NAMES) return { kind: "folder", folder: section };
  return { kind: "folder", folder: "inbox" };
}

// Re-render from the current state, keeping the list's scroll position. The
// search box, sidebar and compose window are never rebuilt, so focus and
// in-progress typing survive every action.
function render() {
  if (!state) return;
  document.body.classList.toggle("layout-alt", state.layout === "alt");
  const scrollTop = viewEl.scrollTop;
  renderFolders();
  const r = route();
  const query = search.trim();
  if (query) {
    if (r.kind === "folder") lastFolder = r.folder;
    viewEl.innerHTML = listHtml(state, null, query, checked);
  } else if (r.kind === "message") {
    const m = state.messages.find((x) => x.id === r.id);
    if (m) viewEl.innerHTML = messageHtml(m);
    else location.hash = "#/inbox"; // message gone (e.g. state reset): fall back
  } else if (r.kind === "sent") {
    const s = state.sent[r.id];
    if (s) viewEl.innerHTML = sentDetailHtml(s);
    else location.hash = "#/sent";
  } else {
    lastFolder = r.folder;
    viewEl.innerHTML = listHtml(state, r.folder, null, checked);
  }
  viewEl.scrollTop = scrollTop;
  renderSurprise();
}

// The slow demo option: after a view change the list shows a loading state for
// a while before the new content appears. The delay is page-only; the state
// has already arrived from the server.
function renderView() {
  clearTimeout(slowTimer);
  const ms = Number(state?.slow) || 0;
  if (ms <= 0) {
    render();
    return;
  }
  renderFolders();
  viewEl.innerHTML =
    '<div class="loading-state" data-label="Loading state" role="status">Loading…</div>';
  slowTimer = setTimeout(render, ms);
}

// The surprise demo option raises a dismissible notice over part of the page.
// It is pure state, so it re-renders with everything else and is gone for good
// once dismissed.
function renderSurprise() {
  const el = document.getElementById("surprise-notice");
  const notice = state?.surprise;
  if (!notice) {
    if (el) el.remove();
    return;
  }
  let panel = el;
  if (!panel) {
    panel = document.createElement("div");
    panel.id = "surprise-notice";
    panel.className = "surprise-notice";
    panel.setAttribute("role", "alert");
    panel.addEventListener("click", (event) => {
      if (event.target.closest('[data-label="Dismiss notice button"]')) {
        dispatch({ type: "dismiss_surprise" });
      }
    });
    document.body.append(panel);
  }
  panel.innerHTML = `<p class="surprise-text">${esc(notice.text)}</p>
    <button type="button" data-label="Dismiss notice button">Close</button>`;
}

function renderFolders() {
  const r = route();
  const activeFolder = r.kind === "folder" ? r.folder : null;
  for (const link of document.querySelectorAll("#folders .folder")) {
    link.classList.toggle("active", link.dataset.folder === activeFolder);
  }
  const unread = state.messages.filter((m) => m.folder === "inbox" && !m.read).length;
  const badge = $("unread-badge");
  badge.textContent = String(unread);
  badge.hidden = unread === 0;
}

async function handleRowAction(btn) {
  const m = state.messages.find((x) => x.id === btn.dataset.id);
  if (!m) return;
  if (btn.dataset.act === "archive") {
    await dispatch({ type: "archive_message", id: m.id });
    toast("Message moved to Archive");
    return;
  }
  if (btn.dataset.act === "delete") {
    const ok = await confirmDialog({ title: "Move to Trash?", confirmLabel: "Delete" });
    if (ok) {
      await dispatch({ type: "delete_message", id: m.id });
      checked.delete(m.id);
      toast("Message moved to Trash");
    }
  }
}

function quoteForReply(m) {
  const quoted = String(m.body)
    .split("\n")
    .filter((l) => l.trim())
    .slice(0, 3)
    .map((l) => `> ${l}`)
    .join("\n");
  return `\n\nOn ${formatDate(m.date, true)}, ${m.from} wrote:\n${quoted}`;
}

async function handleMsgAction(act, m) {
  if (act === "reply") {
    openCompose({
      to: [m.fromEmail],
      subject: m.subject.startsWith("Re:") ? m.subject : `Re: ${m.subject}`,
      body: quoteForReply(m),
      replyTo: m.id,
    });
    return;
  }
  if (act === "delete") {
    const ok = await confirmDialog({ title: "Move to Trash?", confirmLabel: "Delete" });
    if (!ok) return;
    await dispatch({ type: "delete_message", id: m.id });
    checked.delete(m.id);
    toast("Message moved to Trash");
  } else if (act === "archive") {
    await dispatch({ type: "archive_message", id: m.id });
    toast("Message moved to Archive");
  } else if (act === "spam") {
    await dispatch({ type: "spam_message", id: m.id });
    toast("Message moved to Spam");
  } else if (act === "unread") {
    await dispatch({ type: "mark_unread", id: m.id });
    toast("Message marked as unread");
  }
  location.hash = `#/${lastFolder}`;
}

async function onViewClick(e) {
  const actBtn = e.target.closest("[data-act]");
  if (actBtn) {
    e.stopPropagation();
    await handleRowAction(actBtn);
    return;
  }
  const msgBtn = e.target.closest("[data-msg-act]");
  if (msgBtn) {
    const m = state.messages.find((x) => x.id === route().id);
    if (m) await handleMsgAction(msgBtn.dataset.msgAct, m);
    return;
  }
  if (e.target.closest("[data-nav]")) {
    location.hash = `#/${lastFolder}`;
    return;
  }
  const row = e.target.closest("[data-row]");
  if (row && !e.target.closest(".check")) {
    const id = row.dataset.row;
    await dispatch({ type: "open_message", id });
    location.hash = `#/message/${id}`;
    return;
  }
  const sentRow = e.target.closest("[data-sent]");
  if (sentRow) location.hash = `#/sent/${sentRow.dataset.sent}`;
}

function init() {
  $("search-input").addEventListener("input", (e) => {
    search = e.target.value;
    render();
  });
  $("compose-button").addEventListener("click", () => openCompose(null));
  viewEl.addEventListener("click", onViewClick);
  viewEl.addEventListener("change", (e) => {
    const cb = e.target.closest('input[type="checkbox"]');
    if (!cb) return;
    const row = cb.closest("[data-row]");
    if (!row) return;
    if (cb.checked) checked.add(row.dataset.row);
    else checked.delete(row.dataset.row);
    row.classList.toggle("checked", cb.checked);
  });
  initCompose({
    contacts: () => state.contacts,
    send: async (data) => {
      if (!data.subject.trim()) {
        const ok = await confirmDialog({ title: "Send without a subject?", confirmLabel: "Send anyway" });
        if (!ok) return;
      }
      await dispatch({ type: "send_message", ...data });
      closeCompose();
      toast("Message sent");
    },
  });
  window.addEventListener("hashchange", renderView);
  if (!location.hash) location.hash = "#/inbox";
  renderView();
  if (state.popup) whatNewDialog(() => dispatch({ type: "dismiss_popup" }));
}

api("GET", "api/state")
  .then((s) => {
    state = s;
    init();
  })
  .catch((err) => {
    viewEl.innerHTML = `<p class="empty">Could not load mail: ${err.message}</p>`;
  });