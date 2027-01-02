// The overlays that sit on top of every page: the full-screen cookie wall, the newsletter
// popup that appears two seconds after the banner closes, and toasts.
import { ctx } from "./ctx.js";

const $ = (sel) => document.querySelector(sel);

let popupTimer = null;

/** Shows the newsletter popup two seconds after the cookie banner closes (or after load
 *  when cookies were already set). Suppressed once the visitor has dismissed or subscribed. */
export function armPopup(delay) {
  if (popupTimer !== null) return;
  popupTimer = setTimeout(() => {
    popupTimer = null;
    if (ctx.state.cookies !== null && !ctx.state.newsletterDismissed && ctx.state.newsletter === null) {
      ctx.popupOpen = true;
      renderOverlays();
    }
  }, delay);
}

export function renderOverlays() {
  const root = $("#overlays");
  root.innerHTML = "";
  if (ctx.state.cookies === null) root.append(cookieBanner());
  else if (ctx.popupOpen) root.append(newsletterPopup());
  // The surprise demo option raises a dismissible notice over part of the page.
  // It is pure state, so it rides along with every render until dismissed.
  if (ctx.state.surprise) root.append(surpriseNotice());
}

function surpriseNotice() {
  const wrap = document.createElement("div");
  wrap.className = "surprise-notice";
  wrap.setAttribute("role", "alert");
  const text = document.createElement("p");
  text.className = "surprise-text";
  text.textContent = ctx.state.surprise.text;
  const button = document.createElement("button");
  button.type = "button";
  button.dataset.act = "dismiss-surprise";
  button.dataset.label = "Dismiss notice button";
  button.textContent = "Close";
  wrap.append(text, button);
  return wrap;
}

function cookieBanner() {
  const wrap = document.createElement("div");
  wrap.className = "overlay-backdrop";
  wrap.append(ctx.manageOpen ? managePanel() : choiceButtons());
  return wrap;
}

function choiceButtons() {
  const panel = document.createElement("div");
  panel.className = "cookie-panel";
  panel.setAttribute("role", "dialog");
  panel.setAttribute("aria-label", "Your privacy choices");
  panel.innerHTML = `
    <h2>Your privacy choices</h2>
    <p class="intro">The Daily Ledger uses cookies to keep the site running and to understand
    which stories readers value. You can accept all of them, reject them, or choose yourself.</p>
    <div class="cookie-buttons">
      <button type="button" class="btn-primary" data-act="accept-cookies" data-label="Accept all cookies button">Accept all</button>
      <button type="button" class="btn-secondary" data-act="reject-cookies" data-label="Reject all cookies button">Reject all</button>
      <button type="button" class="btn-link" data-act="manage-cookies" data-label="Manage choices button">Manage choices</button>
    </div>`;
  return panel;
}

function managePanel() {
  const rows = [
    ["analytics", "Analytics cookies", "Help us understand which stories readers value."],
    ["ads", "Advertising cookies", "Let partners measure which ads are read."],
    ["personalisation", "Personalisation cookies", "Recommend stories based on what you read here."],
  ];
  const panel = document.createElement("div");
  panel.className = "cookie-panel";
  panel.id = "cookies-manage";
  panel.setAttribute("role", "dialog");
  panel.setAttribute("aria-label", "Manage cookie choices");
  panel.innerHTML = `
    <h2>Manage choices</h2>
    <p class="intro">Turn each kind of cookie on or off, then save.</p>
    ${rows.map(([key, name, desc]) => `
      <label class="switch-row">
        <span class="switch-text">
          <span class="switch-name">${name}</span>
          <span class="switch-desc">${desc}</span>
        </span>
        <input type="checkbox" class="switch-input" data-cookie="${key}" data-label="${name} switch" aria-label="${name}">
        <span class="switch-track" aria-hidden="true"></span>
      </label>`).join("")}
    <div class="cookie-buttons manage-actions">
      <button type="button" class="btn-primary" data-act="save-cookies" data-label="Save choices button">Save choices</button>
      <button type="button" class="btn-link" data-act="back-cookies" data-label="Back to cookie options button">Back</button>
    </div>`;
  return panel;
}

function newsletterPopup() {
  const wrap = document.createElement("div");
  wrap.className = "overlay-backdrop";
  const panel = document.createElement("div");
  panel.className = "popup";
  panel.setAttribute("role", "dialog");
  panel.setAttribute("aria-label", "Newsletter signup");
  const x = `<button type="button" class="popup-x" data-act="popup-close" data-label="Close newsletter popup" aria-label="Close newsletter popup">
      <svg width="13" height="13" viewBox="0 0 14 14" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><path d="M2 2 L12 12 M12 2 L2 12"/></svg>
    </button>`;
  if (ctx.state.newsletter !== null) {
    panel.innerHTML = `${x}
      <h2>You're subscribed</h2>
      <p>The morning brief is on its way to ${escapeText(ctx.state.newsletter)}.</p>
      <button type="button" class="btn-primary btn-block" data-act="popup-done" data-label="Done button">Done</button>`;
  } else {
    panel.innerHTML = `${x}
      <h2>The morning brief</h2>
      <p>One email before breakfast: the day's five stories, nothing else.</p>
      <form id="popup-form" novalidate>
        <input type="email" id="popup-email" placeholder="Your email address" data-label="Newsletter email field" aria-label="Your email address">
        <p class="field-error" id="popup-error" hidden>Enter an email address like name@example.com.</p>
        <button type="submit" class="btn-primary btn-block" data-label="Subscribe to newsletter button">Subscribe</button>
      </form>`;
  }
  wrap.append(panel);
  return wrap;
}

export function escapeText(value) {
  return String(value).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
}

export function toast(message) {
  const el = document.createElement("div");
  el.className = "toast";
  el.textContent = message;
  $("#toasts").append(el);
  setTimeout(() => el.remove(), 2600);
}