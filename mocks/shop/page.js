// Fern & Field page bootstrap. Server state (the view) and page-only state
// (open drawer, open dropdown, typed text, filters) live in `ui`. Every
// state-changing action goes to POST api/action; the page then re-renders from
// the returned view, restoring focus and scroll so nothing jumps under the user.
import { MAX_QTY, createLateBarTracker } from "./app.mjs";
import {
  CHECKOUT_FIELDS, orderPayload, validateAll, validateField,
} from "./page-checkout.js";
import { productChoiceFor, renderApp } from "./page-render.js";

const root = document.getElementById("app");

const ui = {
  view: null,
  route: parseHash(),
  drawerOpen: false,
  dialogOpen: false,
  dropdown: null, // name of the open custom dropdown, or null
  filters: { category: "all", price: "any", sort: "featured", search: "" },
  productChoices: {}, // productId -> {color, size, qty}
  promoDraft: "",
  checkout: {
    fields: { email: "", name: "", address: "", city: "", state: "", zip: "" },
    delivery: "standard",
    gift: false,
    giftMessage: "",
    errors: {},
  },
};

let lastRouteKey = "";
let slowTimer = null; // pending render of the slow demo option

// --- late_bar demo option ----------------------------------------------------
// After each of the first N view changes a 72 px bar slides in at the top of
// the content area and pushes the product grid down, so a click aimed at a
// card can land on the wrong one. The timing rules come from the pure tracker
// in app.mjs; the page owns the DOM, the real timers and the POST that counts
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
  root.querySelector("main")?.querySelector(".late-bar")?.remove();
}

// Called right after every drawn view. A new view cancels a pending bar and
// removes a shown one; a re-render of the same view (an action, a filter)
// keeps the shown bar, which renderApp just wiped with its innerHTML.
function handleLateBar(routeKey) {
  if (routeKey === lateBarRouteKey) {
    const main = root.querySelector("main");
    if (lateBarUp && main && !main.querySelector(".late-bar")) main.prepend(lateBarElement());
    return;
  }
  lateBarRouteKey = routeKey;
  lateBarUp = false;
  lateBarTracker.viewChanged(Number(ui.view?.lateBar) || 0, showLateBar);
}

function showLateBar() {
  if (!ui.view || lateBarUp) return;
  lateBarUp = true;
  root.querySelector("main")?.prepend(lateBarElement());
  // The appearance is logged as an action; the server counts it in barsShown
  // and changes nothing else, so there is no re-render here.
  dispatchAction("lateBarShown");
}

function closeLateBar() {
  if (!lateBarUp) return;
  lateBarUp = false;
  removeLateBarElement(); // the content moves back up
  // Closing is a user action, so the server logs it; nothing else changes.
  dispatchAction("closeLateBar");
}

function parseHash() {
  const parts = location.hash.replace(/^#/, "").split("/").filter(Boolean);
  if (parts[0] === "product" && parts[1]) return { name: "product", id: decodeURIComponent(parts[1]) };
  if (parts[0] === "checkout") return { name: "checkout" };
  if (parts[0] === "order" && parts[1]) return { name: "order", id: decodeURIComponent(parts[1]) };
  return { name: "grid" };
}

// ------------------------------------------------------- focus and scroll care

function captureUI() {
  const active = document.activeElement;
  const focus =
    active && root.contains(active) && active.getAttribute("data-label")
      ? { label: active.getAttribute("data-label"), start: active.selectionStart ?? null, end: active.selectionEnd ?? null }
      : null;
  const scrolls = new Map();
  for (const el of root.querySelectorAll("[data-scroll]")) scrolls.set(el.getAttribute("data-scroll"), el.scrollTop);
  return { focus, scrolls, windowY: window.scrollY };
}

function restoreUI(saved) {
  for (const el of root.querySelectorAll("[data-scroll]")) {
    const top = saved.scrolls.get(el.getAttribute("data-scroll"));
    if (top != null) el.scrollTop = top;
  }
  window.scrollTo(0, saved.windowY);
  if (!saved.focus) return;
  const el = root.querySelector(`[data-label="${CSS.escape(saved.focus.label)}"]`);
  if (!el) return;
  el.focus({ preventScroll: true });
  if (saved.focus.start != null && typeof el.setSelectionRange === "function") {
    try {
      el.setSelectionRange(saved.focus.start, saved.focus.end);
    } catch {
      // Not a text-style input; nothing to restore.
    }
  }
}

function renderNow() {
  const routeKey = `${ui.route.name}:${ui.route.id ?? ""}`;
  const routeChanged = routeKey !== lastRouteKey;
  lastRouteKey = routeKey;
  const saved = captureUI();
  root.innerHTML = renderApp(ui);
  if (routeChanged) window.scrollTo(0, 0); // a new page starts at the top
  else restoreUI(saved);
  positionOpenDropdown();
  document.body.classList.toggle("layout-alt", ui.view?.layout === "alt");
  renderSurprise();
  handleLateBar(routeKey);
}

// Page-only re-renders (filters, drawer, dropdowns) stay instant.
function render() {
  renderNow();
}

// The slow demo option: after a view change the page shows a loading state for
// a while before the new content appears. The delay is page-only; the state has
// already arrived from the server.
function renderView() {
  clearTimeout(slowTimer);
  renderNow();
  const ms = Number(ui.view?.slow) || 0;
  if (ms > 0) {
    root.innerHTML =
      '<div class="loading-state" data-label="Loading state" role="status">Loading…</div>';
    slowTimer = setTimeout(renderNow, ms);
  }
}

// The surprise demo option raises a dismissible notice over part of the page.
// It is pure state, so it rides along with every render until dismissed.
function renderSurprise() {
  let panel = document.getElementById("surprise-notice");
  const notice = ui.view?.surprise;
  if (!notice) {
    if (panel) panel.remove();
    return;
  }
  if (!panel) {
    panel = document.createElement("div");
    panel.id = "surprise-notice";
    panel.className = "surprise-notice";
    panel.setAttribute("role", "alert");
    panel.addEventListener("click", (event) => {
      if (event.target.closest('[data-label="Dismiss notice button"]')) {
        dispatchAction("dismissSurprise").then(renderView);
      }
    });
    document.body.append(panel);
  }
  panel.innerHTML = '<p class="surprise-text"></p>';
  panel.querySelector(".surprise-text").textContent = notice.text;
  const button = document.createElement("button");
  button.type = "button";
  button.setAttribute("data-label", "Dismiss notice button");
  button.textContent = "Close";
  panel.append(button);
}

// Open a dropdown list upwards when there is not enough room below the button.
function positionOpenDropdown() {
  if (!ui.dropdown) return;
  const dropdown = root.querySelector(`.dropdown[data-dropdown="${CSS.escape(ui.dropdown)}"]`);
  const button = dropdown?.querySelector(".dropdown-button");
  if (!button) return;
  const rect = button.getBoundingClientRect();
  const roomBelow = window.innerHeight - rect.bottom;
  dropdown.classList.toggle("drop-up", roomBelow < 280 && rect.top > 280);
}

// ------------------------------------------------------------------ server I/O

async function dispatchAction(type, payload = {}) {
  try {
    const response = await fetch("api/action", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ type, ...payload }),
    });
    if (!response.ok) throw new Error(`action failed with ${response.status}`);
    ui.view = await response.json();
  } catch (error) {
    console.error("Could not apply action", type, error);
  }
}

function navigate(hash) {
  if (location.hash === hash) {
    render();
    return;
  }
  location.hash = hash; // hashchange re-renders
}

function currentProduct() {
  if (ui.route.name !== "product" || !ui.view) return null;
  return ui.view.products.find((p) => p.id === ui.route.id) ?? null;
}

// ------------------------------------------------------------------- handlers

async function applyPromoNow() {
  await dispatchAction("applyPromo", { code: ui.promoDraft });
  if (ui.view.promo) ui.promoDraft = "";
  renderView();
}

async function addProductToCart() {
  const product = currentProduct();
  if (!product) return;
  const choice = productChoiceFor(ui, product);
  await dispatchAction("addToCart", { productId: product.id, color: choice.color, size: choice.size, qty: choice.qty });
  ui.drawerOpen = true; // show the cart so the addition is visible
  renderView();
}

async function changeQty(el) {
  const delta = Number(el.getAttribute("data-delta"));
  if (el.getAttribute("data-scope") === "cart") {
    const line = ui.view.cart[Number(el.getAttribute("data-index"))];
    if (!line) return;
    await dispatchAction("setCartQty", {
      productId: line.productId,
      color: line.color,
      size: line.size,
      qty: line.qty + delta,
    });
    renderView();
    return;
  }
  const product = currentProduct();
  if (!product) return;
  const choice = productChoiceFor(ui, product);
  choice.qty = Math.max(1, Math.min(MAX_QTY, choice.qty + delta));
  render();
}

async function confirmOrder() {
  await dispatchAction("placeOrder", orderPayload(ui));
  ui.dialogOpen = false;
  const orders = ui.view.orders;
  const last = orders[orders.length - 1];
  ui.checkout = {
    fields: { email: "", name: "", address: "", city: "", state: "", zip: "" },
    delivery: "standard",
    gift: false,
    giftMessage: "",
    errors: {},
  };
  if (last) navigate(`#/order/${encodeURIComponent(last.id)}`);
  else renderView();
}

function scrollToField(field) {
  const wrap = root.querySelector(`[data-field-wrap="${field}"]`);
  if (!wrap) return;
  const el = wrap.querySelector(".text-input") ?? wrap.querySelector(".dropdown-button");
  if (!el) return;
  el.scrollIntoView({ block: "center", behavior: "smooth" });
  el.focus({ preventScroll: true });
}

async function onClick(event) {
  const el = event.target.closest("[data-action]");
  const insideDropdown = Boolean(event.target.closest(".dropdown"));
  let needsRender = false;
  let scrollTarget = null;
  if (ui.dropdown && !insideDropdown) {
    ui.dropdown = null;
    needsRender = true;
  }
  if (!el) {
    if (needsRender) render();
    return;
  }
  const action = el.getAttribute("data-action");
  const value = el.getAttribute("data-value");
  switch (action) {
    case "toggle-dropdown": {
      const name = el.getAttribute("data-dropdown");
      ui.dropdown = ui.dropdown === name ? null : name;
      needsRender = true;
      break;
    }
    case "choose-option": {
      const name = el.getAttribute("data-dropdown");
      ui.dropdown = null;
      if (name === "state") {
        ui.checkout.fields.state = value;
        delete ui.checkout.errors.state;
      } else if (name in ui.filters) {
        ui.filters[name] = value;
      }
      needsRender = true;
      break;
    }
    case "toggle-drawer":
      ui.drawerOpen = !ui.drawerOpen;
      needsRender = true;
      break;
    case "close-drawer":
      ui.drawerOpen = false;
      needsRender = true;
      break;
    case "change-qty":
      await changeQty(el);
      break;
    case "remove-line": {
      const line = ui.view.cart[Number(el.getAttribute("data-index"))];
      if (line) {
        await dispatchAction("removeFromCart", { productId: line.productId, color: line.color, size: line.size });
        renderView();
      }
      break;
    }
    case "apply-promo":
      await applyPromoNow();
      break;
    case "clear-promo":
      await dispatchAction("clearPromo");
      renderView();
      break;
    case "goto-checkout":
      ui.drawerOpen = false;
      navigate("#/checkout");
      break;
    case "choose-color":
    case "choose-size": {
      const product = currentProduct();
      if (product) {
        productChoiceFor(ui, product)[action === "choose-color" ? "color" : "size"] = value;
        needsRender = true;
      }
      break;
    }
    case "add-to-cart":
      await addProductToCart();
      break;
    case "clear-filters":
      ui.filters = { category: "all", price: "any", sort: "featured", search: "" };
      needsRender = true;
      break;
    case "place-order": {
      // Validate on submit; errors scroll to the first offending field.
      const errors = validateAll(ui.checkout);
      ui.checkout.errors = errors;
      const firstField = CHECKOUT_FIELDS.find((field) => errors[field]);
      ui.dialogOpen = !firstField;
      scrollTarget = firstField ?? null;
      needsRender = true;
      break;
    }
    case "dialog-back":
      ui.dialogOpen = false;
      needsRender = true;
      break;
    case "dialog-confirm":
      await confirmOrder();
      break;
    default:
      break;
  }
  if (needsRender) render();
  if (scrollTarget) scrollToField(scrollTarget);
}

function onInput(event) {
  const el = event.target.closest("[data-field]");
  if (!el) return;
  const field = el.getAttribute("data-field");
  if (field === "search") {
    ui.filters.search = el.value;
    render(); // live filtering; the caret survives via the focus restore
  } else if (field === "promo") {
    ui.promoDraft = el.value;
  } else if (field === "giftMessage") {
    ui.checkout.giftMessage = el.value;
  } else if (field in ui.checkout.fields) {
    ui.checkout.fields[field] = el.value;
    // Drop the error as soon as the field becomes valid again.
    if (ui.checkout.errors[field] && !validateField(field, el.value)) {
      delete ui.checkout.errors[field];
      patchFieldError(field, "");
    }
  }
}

function onChange(event) {
  const el = event.target.closest("[data-field]");
  if (!el) return;
  const field = el.getAttribute("data-field");
  if (field === "delivery") {
    ui.checkout.delivery = el.value;
    render(); // totals and card styling follow the choice
  } else if (field === "gift") {
    ui.checkout.gift = el.checked;
    render(); // reveals or hides the message box
  }
}

function onFocusOut(event) {
  const el = event.target.closest("[data-field]");
  if (!el) return;
  const field = el.getAttribute("data-field");
  if (!CHECKOUT_FIELDS.includes(field)) return;
  // Clicking a dropdown option must not flash an error before the choice lands.
  if (event.relatedTarget && el.closest(".dropdown")?.contains(event.relatedTarget)) return;
  const message = validateField(field, el.value);
  if (message) ui.checkout.errors[field] = message;
  else delete ui.checkout.errors[field];
  patchFieldError(field, message);
}

function patchFieldError(field, message) {
  const wrap = root.querySelector(`[data-field-wrap="${field}"]`);
  if (!wrap) return;
  wrap.classList.toggle("invalid", Boolean(message));
  const errorEl = wrap.querySelector(".field-error");
  if (errorEl) {
    errorEl.textContent = message;
    errorEl.classList.toggle("show", Boolean(message));
  }
  const input = wrap.querySelector("[data-field]");
  if (input) input.setAttribute("aria-invalid", message ? "true" : "false");
}

function onKeyDown(event) {
  if (event.key === "Escape") {
    if (ui.dialogOpen) ui.dialogOpen = false;
    else if (ui.dropdown) ui.dropdown = null;
    else if (ui.drawerOpen) ui.drawerOpen = false;
    else return;
    render();
    return;
  }
  if (event.key === "Enter") {
    const el = event.target.closest?.("[data-field]");
    if (el && el.getAttribute("data-field") === "promo" && !ui.view.promo) {
      event.preventDefault();
      applyPromoNow();
    }
  }
}

function onHashChange() {
  ui.route = parseHash();
  ui.drawerOpen = false;
  ui.dropdown = null;
  renderView();
}

async function boot() {
  document.addEventListener("click", onClick);
  document.addEventListener("input", onInput);
  document.addEventListener("change", onChange);
  document.addEventListener("focusout", onFocusOut);
  document.addEventListener("keydown", onKeyDown);
  window.addEventListener("hashchange", onHashChange);
  try {
    const response = await fetch("api/state");
    if (!response.ok) throw new Error(`state failed with ${response.status}`);
    ui.view = await response.json();
  } catch (error) {
    console.error("Could not load the shop", error);
    root.innerHTML = `<div class="loading">The shop could not load. Please refresh the page.</div>`;
    return;
  }
  renderView();
}

boot();