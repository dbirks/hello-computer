// The Daily Ledger front-end core: talks to the server, routes with location.hash, and
// re-renders from the view the server returns. Everything that changes meaning goes through
// POST api/action; purely visual things (menus, the search field, typed text) stay in the page.
import { ctx } from "./ctx.js";
import { createLateBarTracker } from "./app.mjs";
import { renderMain } from "./pages.js";
import { armPopup, renderOverlays, toast } from "./overlays.js";
import { wireEvents } from "./handlers.js";

const $ = (sel) => document.querySelector(sel);

export { $ };

const SECTIONS = ["World", "Business", "Tech", "Sports", "Weather"];

let slowTimer = null; // pending render of the slow demo option

// --- late_bar demo option ----------------------------------------------------
// After each of the first N view changes a 72 px bar slides in at the top of
// the content area and pushes the page down, so a click aimed at a row or card
// can land on the wrong one. The timing rules come from the pure tracker in
// app.mjs; the page owns the DOM, the real timers and the POST that counts
// each appearance in the server's barsShown.
const LATE_BAR_TEXT = "Scheduled maintenance tonight at 23:00.";
const lateBarTracker = createLateBarTracker(setTimeout, clearTimeout);
let lateBarRouteKey = null; // the view the current bar belongs to (null: none seen)
let lateBarUp = false; // the bar is in the DOM for the current view

function lateBarElement() {
  const bar = document.createElement("div");
  bar.className = "late-bar";
  bar.setAttribute("role", "status");
  const text = document.createElement("span");
  text.className = "late-bar-text";
  text.textContent = LATE_BAR_TEXT;
  const close = document.createElement("button");
  close.type = "button";
  close.className = "late-bar-close";
  close.textContent = "x";
  close.setAttribute("aria-label", "Close notice");
  close.setAttribute("data-label", "Close notice button");
  close.addEventListener("click", closeLateBar);
  bar.append(text, close);
  return bar;
}

function removeLateBarElement() {
  $("#main").querySelector(".late-bar")?.remove();
}

// Called right after every drawn view. A new view cancels a pending bar and
// removes a shown one; a re-render of the same view (an action, a menu toggle)
// keeps the shown bar, which renderMain just wiped with its innerHTML.
function handleLateBar(routeKey) {
  if (routeKey === lateBarRouteKey) {
    const main = $("#main");
    if (lateBarUp && !main.querySelector(".late-bar")) main.prepend(lateBarElement());
    return;
  }
  lateBarRouteKey = routeKey;
  lateBarUp = false;
  lateBarTracker.viewChanged(Number(ctx.state?.lateBar) || 0, showLateBar);
}

function showLateBar() {
  if (!ctx.state || lateBarUp) return;
  lateBarUp = true;
  $("#main").prepend(lateBarElement());
  // The appearance is logged as an action; the server counts it in barsShown
  // and changes nothing else, so there is no re-render here.
  api("api/action", { type: "late_bar_shown" })
    .then((fresh) => {
      ctx.state = fresh;
    })
    .catch(() => {});
}

function closeLateBar() {
  if (!lateBarUp) return;
  lateBarUp = false;
  removeLateBarElement(); // the content moves back up
  // Closing is a user action, so the server logs it; nothing else changes.
  api("api/action", { type: "close_late_bar" })
    .then((fresh) => {
      ctx.state = fresh;
    })
    .catch(() => {});
}

// ---------------------------------------------------------------------------

async function api(path, body) {
  const res = await fetch(path, body
    ? { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body) }
    : undefined);
  if (!res.ok) throw new Error(`api ${path} failed: ${res.status}`);
  return res.json();
}

/** Runs one server action, then re-renders from the returned view. */
export async function act(type, extra = {}) {
  const hadNoCookies = ctx.state.cookies === null;
  ctx.state = await api("api/action", { type, ...extra });
  if (hadNoCookies && ctx.state.cookies !== null) armPopup(2000);
  renderView();
}

// The slow demo option: after a view change the page shows a loading state for
// a while before the new content appears. The delay is page-only; the state has
// already arrived from the server.
export function renderView(opts = {}) {
  clearTimeout(slowTimer);
  render(opts);
  const ms = Number(ctx.state?.slow) || 0;
  if (ms > 0) {
    $("#main").innerHTML =
      '<div class="loading-state" data-label="Loading state" role="status">Loading…</div>';
    slowTimer = setTimeout(() => render(opts), ms);
  }
}

function parseRoute() {
  const hash = decodeURIComponent(location.hash.replace(/^#/, ""));
  if (hash.startsWith("/article/")) ctx.route = { name: "article", id: hash.slice(9) };
  else if (hash.startsWith("/section/")) ctx.route = { name: "section", slug: hash.slice(9).toLowerCase() };
  else if (hash.startsWith("/search/")) ctx.route = { name: "search", query: hash.slice(8) };
  else ctx.route = { name: "front" };
}

/** Re-renders chrome, page and overlays, keeping focus, typed text and scroll where the
 *  user had them. Typed text is page-only state, so it survives re-renders on purpose. */
let lastRouteKey = null;

export function render(opts = {}) {
  const routeKey = `${ctx.route.name}:${ctx.route.id ?? ctx.route.slug ?? ctx.route.query ?? ""}`;
  const sameRoute = routeKey === lastRouteKey;
  lastRouteKey = routeKey;
  const focus = sameRoute ? captureFocus() : null;
  // Typed text only survives re-renders within the same page; navigating away starts clean.
  const fields = sameRoute ? captureFieldValues() : {};
  const scrollY = window.scrollY;
  document.body.classList.toggle("layout-alt", ctx.state.layout === "alt");
  renderChrome();
  renderMain(ctx.state, ctx.route, { shareOpen: ctx.shareOpen });
  restoreFieldValues(fields);
  renderOverlays();
  handleLateBar(routeKey);
  restoreFocus(focus);
  window.scrollTo(0, opts.scroll === "top" ? 0 : scrollY);
}

function captureFieldValues() {
  const map = {};
  for (const el of document.querySelectorAll("input, textarea")) {
    const label = el.getAttribute("data-label");
    if (label && typeof el.value === "string") map[label] = el.value;
  }
  return map;
}

function restoreFieldValues(map) {
  for (const [label, value] of Object.entries(map)) {
    const el = document.querySelector(`[data-label="${CSS.escape(label)}"]`);
    if (el && typeof el.value === "string" && el.value !== value) el.value = value;
  }
}

function renderChrome() {
  const lead = ctx.state.articles.find((a) => a.id === "a01");
  const link = $("#breakbar-link");
  if (lead) {
    link.textContent = lead.title;
    link.href = `#/article/${lead.id}`;
    link.setAttribute("data-label", `Breaking story link: ${lead.title}`);
  }
  document.body.classList.toggle("breaking", ctx.state.breaking === true && ctx.breakShown);
  for (const a of $("#sections").children) {
    const active = ctx.route.name === "section" && a.dataset.section === ctx.route.slug;
    a.classList.toggle("active", active);
    if (active) a.setAttribute("aria-current", "page");
    else a.removeAttribute("aria-current");
  }
}

// --- focus and scroll preservation across re-renders -------------------------------

function captureFocus() {
  const el = document.activeElement;
  if (!el || el === document.body || el === document.documentElement) return null;
  const label = el.getAttribute("data-label");
  if (!label) return null;
  const cap = { label };
  const act = el.getAttribute("data-act");
  if (act) cap.act = act;
  if (typeof el.value === "string") cap.value = el.value;
  if (typeof el.selectionStart === "number") {
    cap.start = el.selectionStart;
    cap.end = el.selectionEnd;
  }
  return cap;
}

function restoreFocus(cap) {
  if (!cap) return;
  // A control's label can change with state (Save -> Saved), so fall back to data-act.
  let el = document.querySelector(`[data-label="${CSS.escape(cap.label)}"]`);
  if (!el && cap.act) el = document.querySelector(`[data-act="${CSS.escape(cap.act)}"]`);
  if (!el) return;
  el.focus({ preventScroll: true });
  if (typeof el.value === "string" && typeof cap.value === "string" && el.value !== cap.value) {
    el.value = cap.value;
  }
  if (typeof cap.start === "number" && typeof el.setSelectionRange === "function") {
    try {
      el.setSelectionRange(cap.start, cap.end ?? cap.start);
    } catch {
      // some input types reject selection ranges; ignoring keeps re-render safe
    }
  }
}

// --- boot ---------------------------------------------------------------------------

function buildNav() {
  $("#sections").innerHTML = SECTIONS.map((name) => {
    const slug = name.toLowerCase();
    return `<a href="#/section/${slug}" data-section="${slug}" data-label="${name} section link">${name}</a>`;
  }).join("");
}

async function boot() {
  history.scrollRestoration = "manual";
  buildNav();
  wireEvents({ act, render, renderView, toast });
  ctx.state = await api("api/state");
  parseRoute();
  renderView();
  if (ctx.state.breaking === true) {
    setTimeout(() => {
      ctx.breakShown = true;
      renderChrome();
    }, 1000);
  }
  if (ctx.route.name === "article") {
    const known = ctx.state.articles.some((a) => a.id === ctx.route.id);
    if (known && !ctx.state.visited.includes(ctx.route.id)) {
      await act("open_article", { id: ctx.route.id });
      window.scrollTo(0, 0);
    }
  }
  if (ctx.state.cookies !== null && !ctx.state.newsletterDismissed && ctx.state.newsletter === null) {
    armPopup(2000);
  }
}

boot();