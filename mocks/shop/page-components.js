// Building blocks shared by the page renderers: formatting, inline SVG art and
// the two custom controls (div-based dropdowns and quantity steppers).
import { MAX_QTY } from "./app.mjs";

export function esc(value) {
  return String(value ?? "")
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}

// Integer cents to "$36.00". Negative amounts get a real minus sign, never "$-4.80".
export function money(cents) {
  const amount = Math.abs(Math.round(Number(cents) || 0));
  const sign = cents < 0 ? "−" : "";
  return `${sign}$${Math.floor(amount / 100)}.${String(amount % 100).padStart(2, "0")}`;
}

const MONTHS = [
  "January", "February", "March", "April", "May", "June",
  "July", "August", "September", "October", "November", "December",
];

// Turns the fixed "2026-12-21" style dates into prose without touching a clock.
export function formatDate(iso) {
  const [year, month, day] = String(iso).split("-").map(Number);
  if (!year || !month || !day) return String(iso);
  return `${day} ${MONTHS[month - 1]} ${year}`;
}

// ---------------------------------------------------------------------- icons

export const leafLogo = `<svg class="logo-mark" viewBox="0 0 24 24" aria-hidden="true"><path d="M12 21C4.5 17.5 3 8.5 5 3c9 0 16 5 15 11-1 5-4.5 7-8 7z" fill="currentColor"/><path d="M12 20c-.5-6 1.5-11 6.5-14.5" stroke="#f7f4ec" stroke-width="1.3" fill="none" opacity=".75"/></svg>`;

export const cartIcon = `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M6 8h12l-1.2 12.2a1.8 1.8 0 0 1-1.8 1.8H9a1.8 1.8 0 0 1-1.8-1.8z"/><path d="M9 10V6a3 3 0 0 1 6 0v4"/></svg>`;

export const closeIcon = `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><path d="M6 6l12 12M18 6L6 18"/></svg>`;

export const chevronIcon = `<svg class="chevron" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4 6l4 4 4-4"/></svg>`;

export const trashIcon = `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4 7h16M9 7V5a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v2M6 7l1 13h10l1-13M10 11v6M14 11v6"/></svg>`;

export const checkIcon = `<svg class="option-check" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3 8.5l3.5 3.5L13 4"/></svg>`;

export const backArrow = `<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M10 3L5 8l5 5"/></svg>`;

export const checkCircleIcon = `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="10"/><path d="M7.5 12.5l3 3 6-7"/></svg>`;

// --------------------------------------------------------------- product art
// Flat, deterministic illustrations per category, tinted with the product colour.

function planterArt(hex) {
  return `<svg class="art" viewBox="0 0 120 100" aria-hidden="true">
    <ellipse cx="60" cy="90" rx="34" ry="5" fill="#26312a" opacity=".08"/>
    <path d="M60 52C50 36 38 32 28 34c5 14 19 22 32 18z" fill="#5d7d4f"/>
    <path d="M60 52c10-18 22-22 32-19-5 14-19 23-32 19z" fill="#6f9159"/>
    <path d="M60 52c-1-12 0-22 2-30" stroke="#5d7d4f" stroke-width="4" fill="none" stroke-linecap="round"/>
    <path d="M38 58h44l-6 30H44z" fill="${hex}"/>
    <rect x="34" y="49" width="52" height="10" rx="4" fill="${hex}"/>
    <rect x="34" y="49" width="52" height="10" rx="4" fill="#ffffff" opacity=".18"/>
  </svg>`;
}

function toolArt(hex) {
  return `<svg class="art" viewBox="0 0 120 100" aria-hidden="true">
    <ellipse cx="60" cy="90" rx="30" ry="5" fill="#26312a" opacity=".08"/>
    <rect x="54" y="10" width="12" height="30" rx="6" fill="#8a5a44"/>
    <rect x="55" y="38" width="10" height="7" rx="2" fill="#77706a"/>
    <path d="M60 45C44 53 40 68 60 88c20-20 16-35 0-43z" fill="${hex}"/>
    <path d="M60 50v30" stroke="#ffffff" opacity=".35" stroke-width="3" stroke-linecap="round"/>
  </svg>`;
}

function textileArt(hex) {
  return `<svg class="art" viewBox="0 0 120 100" aria-hidden="true">
    <ellipse cx="60" cy="88" rx="36" ry="5" fill="#26312a" opacity=".08"/>
    <rect x="26" y="24" width="68" height="16" rx="5" fill="${hex}"/>
    <rect x="30" y="40" width="60" height="16" rx="5" fill="${hex}" opacity=".78"/>
    <rect x="34" y="56" width="52" height="16" rx="5" fill="${hex}" opacity=".56"/>
    <path d="M42 72v9M50 72v9M58 72v9M66 72v9M74 72v9" stroke="${hex}" stroke-width="2" stroke-linecap="round" opacity=".8"/>
  </svg>`;
}

function candleArt(hex) {
  return `<svg class="art" viewBox="0 0 120 100" aria-hidden="true">
    <ellipse cx="60" cy="88" rx="28" ry="5" fill="#26312a" opacity=".08"/>
    <rect x="44" y="42" width="32" height="44" rx="4" fill="${hex}"/>
    <rect x="44" y="42" width="32" height="8" rx="4" fill="#ffffff" opacity=".22"/>
    <path d="M60 42v-8" stroke="#4a4a48" stroke-width="3" stroke-linecap="round"/>
    <path d="M60 14c8 10 8 18 0 20-8-2-8-10 0-20z" fill="#e8a33d"/>
    <path d="M60 22c4 5 4 9 0 10-4-1-4-5 0-10z" fill="#f6d488"/>
  </svg>`;
}

function kitchenArt(hex) {
  return `<svg class="art" viewBox="0 0 120 100" aria-hidden="true">
    <ellipse cx="58" cy="88" rx="30" ry="5" fill="#26312a" opacity=".08"/>
    <path d="M48 12c-4 6 4 8 0 14M62 10c-4 6 4 8 0 14" stroke="#9aa79e" stroke-width="3" fill="none" stroke-linecap="round" opacity=".7"/>
    <path d="M78 44h5a12 12 0 0 1 0 24h-5" fill="none" stroke="${hex}" stroke-width="7"/>
    <path d="M34 34h44v34a12 12 0 0 1-12 12H46a12 12 0 0 1-12-12z" fill="${hex}"/>
    <ellipse cx="56" cy="34" rx="22" ry="5" fill="#ffffff" opacity=".3"/>
  </svg>`;
}

const ART = {
  Planters: planterArt,
  "Garden tools": toolArt,
  Textiles: textileArt,
  Candles: candleArt,
  Kitchen: kitchenArt,
};

export function art(category, hex) {
  return (ART[category] ?? planterArt)(hex);
}

// ------------------------------------------------------------------ controls

// A div-based dropdown (never a native select). `options` are {value, text} pairs;
// every option gets a unique data-label built from `labelPrefix`.
export function dropdown({ name, buttonLabel, value, valueText, options, open, labelPrefix, width, dataScroll }) {
  const list = open
    ? `<div class="dropdown-list" role="listbox" aria-label="${esc(labelPrefix)}"${dataScroll ? ` data-scroll="${esc(dataScroll)}"` : ""}>
        ${options
          .map((option) => {
            const selected = option.value === value;
            return `<button type="button" role="option" aria-selected="${selected}" class="dropdown-option${selected ? " selected" : ""}" data-action="choose-option" data-dropdown="${esc(name)}" data-value="${esc(option.value)}" data-label="${esc(`${labelPrefix} option: ${option.text}`)}">${esc(option.text)}${selected ? checkIcon : ""}</button>`;
          })
          .join("")}
      </div>`
    : "";
  return `<div class="dropdown${open ? " open" : ""}${width ? ` ${width}` : ""}" data-dropdown="${esc(name)}">
    <button type="button" class="dropdown-button${value ? "" : " placeholder"}" data-action="toggle-dropdown" data-dropdown="${esc(name)}" data-label="${esc(buttonLabel)}" aria-expanded="${Boolean(open)}" aria-haspopup="listbox">
      <span class="dropdown-value">${esc(valueText)}</span>${chevronIcon}
    </button>
    ${list}
  </div>`;
}

// Quantity stepper. `name` (a product name) makes the labels unique per cart line.
export function stepper({ scope, index, qty, name, small }) {
  const down = name ? `Decrease quantity for ${name}` : "Decrease quantity";
  const up = name ? `Increase quantity for ${name}` : "Increase quantity";
  const scopeAttrs = scope === "cart" ? `data-scope="cart" data-index="${index}"` : `data-scope="product"`;
  return `<div class="stepper${small ? " small" : ""}">
    <button type="button" ${scopeAttrs} data-action="change-qty" data-delta="-1" data-label="${esc(`${down} button`)}"${qty <= 1 ? " disabled" : ""}>−</button>
    <span class="stepper-value" aria-live="polite">${qty}</span>
    <button type="button" ${scopeAttrs} data-action="change-qty" data-delta="1" data-label="${esc(`${up} button`)}"${qty >= MAX_QTY ? " disabled" : ""}>+</button>
  </div>`;
}