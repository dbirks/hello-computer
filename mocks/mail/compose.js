// The compose window: recipients with autocomplete, subject, body, send, discard.
// Picking recipients is page-only; pressing Send calls onSubmit so page.js can
// ask "Send without a subject?" and POST api/action, then close us.

import { icon } from "./icons.js";

let els = null;
let getContacts = () => [];
let onSubmit = () => {};
let recipients = []; // { name, email } chips, in order
let suggestions = []; // contact objects currently offered under the To field
let highlight = 0; // index into suggestions chosen with the arrow keys
let replyTo = null; // id of the message we are replying to, or null

const MAX_SUGGESTIONS = 6;

export function initCompose({ contacts, send }) {
  getContacts = contacts;
  onSubmit = send;
  els = {
    window: document.getElementById("compose"),
    chips: document.getElementById("to-chips"),
    to: document.getElementById("to-input"),
    sugg: document.getElementById("to-suggestions"),
    subject: document.getElementById("subject-input"),
    body: document.getElementById("body-input"),
    send: document.getElementById("send-button"),
    discard: document.getElementById("compose-discard"),
  };
  els.send.addEventListener("click", trySend);
  els.discard.addEventListener("click", closeCompose);
  els.to.addEventListener("input", updateSuggestions);
  els.to.addEventListener("keydown", onToKeydown);
  // Delay hiding so a mousedown on a suggestion still lands (see below).
  els.to.addEventListener("blur", () => setTimeout(hideSuggestions, 150));
  els.sugg.addEventListener("mousedown", (e) => {
    const li = e.target.closest("li[data-index]");
    if (!li) return;
    e.preventDefault(); // keep focus in the To field
    pick(Number(li.dataset.index));
  });
}

export function openCompose(prefill) {
  recipients = [];
  replyTo = prefill && typeof prefill.replyTo === "string" ? prefill.replyTo : null;
  for (const email of prefill?.to ?? []) addRecipient({ email });
  els.subject.value = prefill?.subject ?? "";
  els.body.value = prefill?.body ?? "";
  els.to.value = "";
  els.window.hidden = false;
  hideSuggestions();
  renderChips();
  els.to.focus();
}

export function closeCompose() {
  recipients = [];
  replyTo = null;
  els.window.hidden = true;
  els.to.value = "";
  els.subject.value = "";
  els.body.value = "";
  hideSuggestions();
  renderChips();
}

function addRecipient({ name = "", email }) {
  const clean = String(email).trim();
  if (!clean) return;
  if (recipients.some((r) => r.email.toLowerCase() === clean.toLowerCase())) return;
  // Prefer the contact's display name so chips read like real mail clients.
  const contact = getContacts().find((c) => c.email.toLowerCase() === clean.toLowerCase());
  recipients.push({ name: name || contact?.name || clean, email: clean });
}

function renderChips() {
  els.chips.replaceChildren();
  recipients.forEach((r, i) => {
    const chip = document.createElement("span");
    chip.className = "chip";
    const label = document.createElement("span");
    label.className = "chip-name";
    label.textContent = r.name;
    const remove = document.createElement("button");
    remove.type = "button";
    remove.className = "chip-remove";
    remove.dataset.label = `Remove recipient ${r.name}`;
    remove.setAttribute("aria-label", `Remove recipient ${r.name}`);
    remove.innerHTML = icon("close", 14);
    remove.addEventListener("click", () => {
      recipients.splice(i, 1);
      renderChips();
      els.to.focus();
    });
    chip.append(label, remove);
    els.chips.append(chip);
  });
}

function updateSuggestions() {
  const query = els.to.value.trim().toLowerCase();
  if (query.length < 1) {
    hideSuggestions();
    return;
  }
  suggestions = getContacts()
    .filter(
      (c) =>
        !recipients.some((r) => r.email.toLowerCase() === c.email.toLowerCase()) &&
        (c.name.toLowerCase().includes(query) || c.email.toLowerCase().includes(query)),
    )
    .slice(0, MAX_SUGGESTIONS);
  highlight = 0;
  renderSuggestions();
}

function renderSuggestions() {
  if (!suggestions.length) {
    hideSuggestions();
    return;
  }
  els.sugg.replaceChildren();
  suggestions.forEach((c, i) => {
    const li = document.createElement("li");
    li.dataset.index = String(i);
    li.dataset.label = `Contact ${c.name}`;
    if (i === highlight) li.className = "highlight";
    const name = document.createElement("span");
    name.className = "sugg-name";
    name.textContent = c.name;
    const email = document.createElement("span");
    email.className = "sugg-email";
    email.textContent = c.email;
    li.append(name, email);
    els.sugg.append(li);
  });
  els.sugg.hidden = false;
}

function hideSuggestions() {
  suggestions = [];
  highlight = 0;
  if (els) els.sugg.hidden = true;
}

function pick(index) {
  const contact = suggestions[index];
  if (!contact) return;
  addRecipient(contact);
  els.to.value = "";
  hideSuggestions();
  renderChips();
  els.to.focus();
}

function commitTypedAddress() {
  const typed = els.to.value.trim();
  if (!typed) return;
  addRecipient({ email: typed });
  els.to.value = "";
}

function onToKeydown(e) {
  if (e.key === "Enter" || e.key === ",") {
    e.preventDefault();
    if (!els.sugg.hidden && suggestions.length) {
      pick(Math.min(highlight, suggestions.length - 1));
    } else {
      commitTypedAddress();
      hideSuggestions();
      renderChips();
    }
    return;
  }
  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    if (!suggestions.length) return;
    e.preventDefault();
    const step = e.key === "ArrowDown" ? 1 : suggestions.length - 1;
    highlight = (highlight + step) % suggestions.length;
    renderSuggestions();
    return;
  }
  if (e.key === "Backspace" && !els.to.value && recipients.length) {
    recipients.pop();
    renderChips();
  }
}

function trySend() {
  commitTypedAddress(); // a typed-but-not-picked address still goes out
  hideSuggestions();
  renderChips();
  if (!recipients.length) {
    els.to.focus();
    return;
  }
  onSubmit({
    to: recipients.map((r) => r.email),
    subject: els.subject.value,
    body: els.body.value,
    replyTo,
  });
}