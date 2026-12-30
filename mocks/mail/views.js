// HTML builders for the three views: the folder/search list, an opened
// message, and an opened sent message. Pure string building; page.js owns
// the state and the events.

import { icon } from "./icons.js";
import { FOLDER_NAMES, esc, formatDate, snippet, rowLabel, bodyHtml } from "./format.js";

// The list view: heading plus rows for one folder, or for a search query
// across every folder when query is non-empty.
export function listHtml(state, folder, query, checked) {
  let html;
  if (query) {
    const rows = searchMatches(state.messages, query);
    html = `<h1 class="list-heading">Search results for \u201c${esc(query)}\u201d</h1>`;
    html += rows.length
      ? rows.map((m) => messageRow(m, checked)).join("")
      : `<p class="empty">No messages match your search.</p>`;
  } else if (folder === "sent") {
    html = `<h1 class="list-heading">Sent \u00b7 ${state.sent.length} ${state.sent.length === 1 ? "message" : "messages"}</h1>`;
    html += sentRowsHtml(state.sent);
  } else {
    const name = FOLDER_NAMES[folder] ?? "Inbox";
    const rows = state.messages.filter((m) => m.folder === folder);
    html = `<h1 class="list-heading">${esc(name)} \u00b7 ${rows.length} ${rows.length === 1 ? "message" : "messages"}</h1>`;
    html += rows.length
      ? rows.map((m) => messageRow(m, checked)).join("")
      : `<p class="empty">No messages in ${esc(name)} yet.</p>`;
  }
  return html;
}

function searchMatches(messages, query) {
  const q = query.toLowerCase();
  return messages.filter((m) => `${m.from} ${m.fromEmail} ${m.subject} ${m.body}`.toLowerCase().includes(q));
}

function messageRow(m, checked) {
  const subject = m.subject || "(no subject)";
  const cls = ["row", m.read ? "" : "unread", checked.has(m.id) ? "checked" : ""].join(" ");
  return `
  <div class="${cls}" data-row="${esc(m.id)}" data-label="Open message from ${esc(m.from)} about ${esc(subject)}">
    <label class="check"><input type="checkbox" data-label="${esc(`Checkbox for the message from ${m.from} about ${subject}`)}"${checked.has(m.id) ? " checked" : ""} aria-label="Select message from ${esc(m.from)} about ${esc(subject)}"></label>
    <button class="row-icon" type="button" data-act="archive" data-id="${esc(m.id)}" data-label="${esc(rowLabel("Archive button", m))}" title="Archive">${icon("archive", 18)}</button>
    <span class="row-from">${esc(m.from)}</span>
    <span class="row-subject">${esc(subject)}</span>
    <span class="row-snippet">${esc(snippet(m.body))}</span>
    <span class="row-date">${esc(formatDate(m.date))}</span>
    <button class="row-icon" type="button" data-act="delete" data-id="${esc(m.id)}" data-label="${esc(rowLabel("Delete button", m))}" title="Delete">${icon("trash", 18)}</button>
  </div>`;
}

function sentRowsHtml(sent) {
  if (!sent.length) return `<p class="empty">No messages in Sent yet.</p>`;
  return sent
    .map(
      (s, i) => `
    <div class="row sent-row" data-sent="${i}" data-label="Open sent message to ${esc(s.to.join(", ") || "nobody")} about ${esc(s.subject || "(no subject)")}">
      <span class="row-spacer"></span>
      <span class="row-from">To: ${esc(s.to.join(", ") || "nobody")}</span>
      <span class="row-subject">${esc(s.subject || "(no subject)")}</span>
      <span class="row-snippet">${esc(snippet(s.body))}</span>
      <span class="row-date">${esc(formatDate(s.date))}</span>
    </div>`,
    )
    .join("");
}

export function messageHtml(m) {
  const initials = m.from
    .split(/\s+/)
    .map((w) => w[0])
    .slice(0, 2)
    .join("")
    .toUpperCase();
  return `
  <div class="message">
    <div class="msg-top">
      <button class="icon-button" type="button" data-nav="back" data-label="Back button" title="Back">${icon("back", 20)}</button>
      <div class="msg-actions">
        <button type="button" data-msg-act="reply" data-label="Reply button">${icon("reply", 16)}<span>Reply</span></button>
        <button type="button" data-msg-act="archive" data-label="${esc(rowLabel("Archive button", m))}">${icon("archive", 16)}<span>Archive</span></button>
        <button type="button" data-msg-act="delete" data-label="${esc(rowLabel("Delete button", m))}">${icon("trash", 16)}<span>Delete</span></button>
        <button type="button" data-msg-act="spam" data-label="${esc(rowLabel("Mark as spam button", m))}">${icon("spam", 16)}<span>Mark as spam</span></button>
        <button type="button" data-msg-act="unread" data-label="${esc(rowLabel("Mark as unread button", m))}">${icon("openMail", 16)}<span>Mark as unread</span></button>
      </div>
    </div>
    <h1 class="msg-subject">${esc(m.subject || "(no subject)")}</h1>
    <div class="msg-meta">
      <span class="avatar" aria-hidden="true">${esc(initials)}</span>
      <div class="msg-sender">
        <span class="msg-from">${esc(m.from)}</span>
        <span class="msg-email">&lt;${esc(m.fromEmail)}&gt;</span>
      </div>
      <span class="msg-date">to me \u00b7 ${esc(formatDate(m.date, true))}</span>
    </div>
    <div class="msg-body">${bodyHtml(m.body)}</div>
  </div>`;
}

export function sentDetailHtml(s) {
  return `
  <div class="message">
    <div class="msg-top">
      <button class="icon-button" type="button" data-nav="back" data-label="Back button" title="Back">${icon("back", 20)}</button>
    </div>
    <h1 class="msg-subject">${esc(s.subject || "(no subject)")}</h1>
    <div class="msg-meta">
      <span class="avatar" aria-hidden="true">@</span>
      <div class="msg-sender">
        <span class="msg-from">to ${esc(s.to.join(", ") || "nobody")}</span>
      </div>
      <span class="msg-date">${esc(formatDate(s.date, true))}${s.replyTo ? " \u00b7 reply" : ""}</span>
    </div>
    <div class="msg-body">${s.body ? bodyHtml(s.body) : '<p class="empty">(no content)</p>'}</div>
  </div>`;
}