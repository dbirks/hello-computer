// The checkout page, its inline validation and the review dialog.
// Typed text lives in page state (ui.checkout) until "Place order" sends it.
import { art, backArrow, dropdown, esc, money } from "./page-components.js";

// The fifty states, for the scrollable custom dropdown.
export const STATES = [
  "Alabama", "Alaska", "Arizona", "Arkansas", "California", "Colorado", "Connecticut", "Delaware",
  "Florida", "Georgia", "Hawaii", "Idaho", "Illinois", "Indiana", "Iowa", "Kansas", "Kentucky",
  "Louisiana", "Maine", "Maryland", "Massachusetts", "Michigan", "Minnesota", "Mississippi",
  "Missouri", "Montana", "Nebraska", "Nevada", "New Hampshire", "New Jersey", "New Mexico",
  "New York", "North Carolina", "North Dakota", "Ohio", "Oklahoma", "Oregon", "Pennsylvania",
  "Rhode Island", "South Carolina", "South Dakota", "Tennessee", "Texas", "Utah", "Vermont",
  "Virginia", "Washington", "West Virginia", "Wisconsin", "Wyoming",
];

// Field order decides where a failed submit scrolls to.
export const CHECKOUT_FIELDS = ["email", "name", "address", "city", "state", "zip"];

const VALIDATORS = {
  email: (value) => {
    const text = value.trim();
    if (!text) return "Enter your email address.";
    if (!text.includes("@")) return "Enter an email address with an @.";
    return "";
  },
  name: (value) => (value.trim() ? "" : "Enter your full name."),
  address: (value) => (value.trim() ? "" : "Enter your street address."),
  city: (value) => (value.trim() ? "" : "Enter your city."),
  state: (value) => (value ? "" : "Choose a state."),
  zip: (value) => {
    const text = value.trim();
    if (!text) return "Enter your ZIP code.";
    if (!/^\d{5}$/.test(text)) return "ZIP codes have exactly 5 digits.";
    return "";
  },
};

export function validateField(field, value) {
  return VALIDATORS[field] ? VALIDATORS[field](value ?? "") : "";
}

export function validateAll(checkout) {
  const errors = {};
  for (const field of CHECKOUT_FIELDS) {
    const message = validateField(field, checkout.fields[field]);
    if (message) errors[field] = message;
  }
  return errors;
}

export function orderPayload(ui) {
  const checkout = ui.checkout;
  return {
    email: checkout.fields.email,
    name: checkout.fields.name,
    address: checkout.fields.address,
    city: checkout.fields.city,
    state: checkout.fields.state,
    zip: checkout.fields.zip,
    delivery: checkout.delivery,
    giftMessage: checkout.gift ? checkout.giftMessage : "",
  };
}

function textField(ui, field, labelText, { inputmode, placeholder } = {}) {
  const checkout = ui.checkout;
  const error = checkout.errors[field];
  return `<div class="field${error ? " invalid" : ""}" data-field-wrap="${field}">
    <label class="field-label" for="f-${field}">${esc(labelText)}</label>
    <input class="text-input" id="f-${field}" type="text"${inputmode ? ` inputmode="${inputmode}"` : ""} data-field="${field}" data-label="${esc(`${labelText} field`)}" value="${esc(checkout.fields[field])}" placeholder="${esc(placeholder ?? "")}" autocomplete="off" aria-invalid="${error ? "true" : "false"}">
    <p class="field-error${error ? " show" : ""}" data-error-for="${field}">${esc(error ?? "")}</p>
  </div>`;
}

function stateField(ui) {
  const checkout = ui.checkout;
  const error = checkout.errors.state;
  const options = STATES.map((name) => ({ value: name, text: name }));
  return `<div class="field${error ? " invalid" : ""}" data-field-wrap="state">
    <span class="field-label" id="state-label">State</span>
    ${dropdown({
      name: "state",
      buttonLabel: "State dropdown",
      value: checkout.fields.state,
      valueText: checkout.fields.state || "Select a state",
      options,
      open: ui.dropdown === "state",
      labelPrefix: "State",
      dataScroll: "state-list",
    })}
    <p class="field-error${error ? " show" : ""}" data-error-for="state">${esc(error ?? "")}</p>
  </div>`;
}

export function renderCheckout(ui, view) {
  if (view.cart.length === 0) {
    return `<main class="page notice-page">
      <div class="notice-card">
        <h1>Your cart is empty</h1>
        <p>Add something from the shop and come back.</p>
        <a class="btn primary" href="#/" data-label="Back to shopping link">Back to shopping</a>
      </div>
    </main>`;
  }
  const checkout = ui.checkout;
  const delivery = view.deliveries.find((d) => d.id === checkout.delivery) ?? view.deliveries[0];
  const summary = view.cartSummary;
  const total = summary.total + delivery.cost;
  return `<main class="page checkout-page">
    <a class="back-link" href="#/" data-label="Back to shopping link">${backArrow} Back to shopping</a>
    <h1 class="checkout-title">Checkout</h1>
    <div class="checkout-layout">
      <div class="checkout-main">
        <section class="checkout-card" aria-label="Contact details">
          <h2>Contact</h2>
          ${textField(ui, "email", "Email", { inputmode: "email", placeholder: "you@example.com" })}
          ${textField(ui, "name", "Full name", { placeholder: "First and last name" })}
          ${textField(ui, "address", "Address", { placeholder: "Street number and name" })}
          ${textField(ui, "city", "City")}
          ${stateField(ui)}
          ${textField(ui, "zip", "ZIP code", { inputmode: "numeric", placeholder: "5 digits" })}
        </section>
        <section class="checkout-card" aria-label="Delivery">
          <h2>Delivery</h2>
          <div class="delivery-cards" role="radiogroup" aria-label="Delivery choice">
            ${view.deliveries
              .map((option) => {
                const selected = checkout.delivery === option.id;
                return `<label class="delivery-card${selected ? " selected" : ""}">
                  <input type="radio" name="delivery" value="${esc(option.id)}" data-field="delivery" data-label="${esc(`${option.label} option`)}"${selected ? " checked" : ""}>
                  <span class="delivery-radio" aria-hidden="true"></span>
                  <span class="delivery-body">
                    <span class="delivery-name">${esc(option.label)}</span>
                    <span class="delivery-detail">${esc(option.detail)}</span>
                  </span>
                  <span class="delivery-cost">${option.cost ? money(option.cost) : "Free"}</span>
                </label>`;
              })
              .join("")}
          </div>
          <label class="gift-check">
            <input type="checkbox" data-field="gift" data-label="Gift message checkbox"${checkout.gift ? " checked" : ""}>
            <span>Add a gift message</span>
          </label>
          ${checkout.gift ? `<textarea class="text-input gift-message" rows="3" data-field="giftMessage" data-label="Gift message textarea" placeholder="A short note to go with the order">${esc(checkout.giftMessage)}</textarea>` : ""}
        </section>
      </div>
      <aside class="checkout-side">
        <section class="checkout-card" aria-label="Order summary">
          <h2>Order summary</h2>
          <ul class="summary-items">
            ${view.cart
              .map(
                (line) => `<li>
                  <span class="summary-item-name">${esc(line.name)} <span class="item-qty">×${line.qty}</span></span>
                  <span class="summary-item-total">${money(line.lineTotal)}</span>
                </li>`,
              )
              .join("")}
          </ul>
          <dl class="summary">
            <div><dt>Subtotal</dt><dd>${money(summary.subtotal)}</dd></div>
            ${summary.discount ? `<div class="discount-row"><dt>Discount (${esc(view.promo)})</dt><dd>−${money(summary.discount)}</dd></div>` : ""}
            <div><dt>${esc(delivery.label)}</dt><dd>${delivery.cost ? money(delivery.cost) : "Free"}</dd></div>
            <div class="summary-total"><dt>Total</dt><dd>${money(total)}</dd></div>
          </dl>
          <button type="button" class="btn primary wide" data-action="place-order" data-label="Place order button">Place order</button>
        </section>
      </aside>
    </div>
  </main>`;
}

export function renderDialog(ui, view) {
  const checkout = ui.checkout;
  const delivery = view.deliveries.find((d) => d.id === checkout.delivery) ?? view.deliveries[0];
  const total = view.cartSummary.total + delivery.cost;
  const count = view.cartSummary.itemCount;
  return `<div class="overlay">
    <div class="dialog" role="dialog" aria-modal="true" aria-labelledby="dialog-title">
      <h2 id="dialog-title">Place this order for ${money(total)}?</h2>
      <p class="dialog-detail">${count} item${count === 1 ? "" : "s"} · ${esc(delivery.label)}</p>
      <div class="dialog-actions">
        <button type="button" class="btn secondary" data-action="dialog-back" data-label="Go back button">Go back</button>
        <button type="button" class="btn primary" data-action="dialog-confirm" data-label="Confirm place order button">Place order</button>
      </div>
    </div>
  </div>`;
}

// Small thumbnail art for cart lines, tinted by the chosen colour.
export function lineArt(view, line) {
  const product = view.products.find((p) => p.id === line.productId);
  if (!product) return "";
  const color = product.colors.find((c) => c.name === line.color) ?? product.colors[0];
  return art(product.category, color.hex);
}