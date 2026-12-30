// Turns page state into HTML: header, product grid, product page, cart drawer,
// order confirmation and footer. Checkout lives in page-checkout.js.
import {
  art, backArrow, cartIcon, checkCircleIcon, closeIcon, dropdown, esc, formatDate, leafLogo, money, stepper, trashIcon,
} from "./page-components.js";
import { lineArt, renderCheckout, renderDialog } from "./page-checkout.js";

const PRICE_RANGES = [
  { value: "any", text: "Any price", test: () => true },
  { value: "under25", text: "Under $25", test: (p) => p.price < 2500 },
  { value: "25to50", text: "$25 to $50", test: (p) => p.price >= 2500 && p.price <= 5000 },
  { value: "over50", text: "Over $50", test: (p) => p.price > 5000 },
];

const SORTS = [
  { value: "featured", text: "Featured", test: null },
  { value: "price-asc", text: "Price: low to high", test: (a, b) => a.price - b.price },
  { value: "price-desc", text: "Price: high to low", test: (a, b) => b.price - a.price },
  { value: "name", text: "Name: A to Z", test: (a, b) => a.name.localeCompare(b.name) },
];

function visibleProducts(view, filters) {
  const search = filters.search.trim().toLowerCase();
  const range = PRICE_RANGES.find((r) => r.value === filters.price) ?? PRICE_RANGES[0];
  let products = view.products.filter((p) => {
    if (filters.category !== "all" && p.category !== filters.category) return false;
    if (!range.test(p)) return false;
    if (search) {
      const haystack = `${p.name} ${p.category} ${p.description}`.toLowerCase();
      if (!haystack.includes(search)) return false;
    }
    return true;
  });
  const sort = SORTS.find((s) => s.value === filters.sort);
  if (sort && sort.test) products = [...products].sort(sort.test);
  return products;
}

function optionText(list, value) {
  return list.find((o) => o.value === value)?.text ?? "";
}

function renderHeader(view, ui) {
  const count = view.cartSummary.itemCount;
  return `<header class="site-header">
    <a class="brand" href="#/" data-label="Fern and Field home link">${leafLogo}<span>Fern &amp; Field</span></a>
    <button type="button" class="cart-button" data-action="toggle-drawer" data-label="Open cart button" aria-expanded="${ui.drawerOpen}">
      ${cartIcon}<span>Cart</span>${count ? `<span class="cart-badge">${count}</span>` : ""}
    </button>
  </header>
  <div class="promo-banner">10% off your first order with code <strong>FERN10</strong></div>`;
}

function productCard(product) {
  const soldOut = product.sizes.every((size) => !size.inStock);
  return `<a class="card" href="#/product/${encodeURIComponent(product.id)}" data-label="${esc(`${product.name} product link`)}">
    <span class="card-art">${art(product.category, product.colors[0].hex)}</span>
    ${soldOut ? `<span class="sold-out-badge">Sold out</span>` : ""}
    <span class="card-body">
      <span class="card-category">${esc(product.category)}</span>
      <span class="card-name">${esc(product.name)}</span>
      <span class="card-price">${money(product.price)}</span>
    </span>
  </a>`;
}

function renderGrid(view, ui) {
  const products = visibleProducts(view, ui.filters);
  const categoryOptions = [{ value: "all", text: "All categories" }, ...view.categories.map((c) => ({ value: c, text: c }))];
  const toolbar = `<section class="toolbar" aria-label="Product filters">
    <input type="search" class="text-input search-input" data-field="search" data-label="Search products input" placeholder="Search products" value="${esc(ui.filters.search)}" autocomplete="off">
    ${dropdown({ name: "category", buttonLabel: "Category filter dropdown", value: ui.filters.category, valueText: optionText(categoryOptions, ui.filters.category), options: categoryOptions, open: ui.dropdown === "category", labelPrefix: "Category", width: "w-200" })}
    ${dropdown({ name: "price", buttonLabel: "Price filter dropdown", value: ui.filters.price, valueText: optionText(PRICE_RANGES, ui.filters.price), options: PRICE_RANGES, open: ui.dropdown === "price", labelPrefix: "Price", width: "w-170" })}
    ${dropdown({ name: "sort", buttonLabel: "Sort dropdown", value: ui.filters.sort, valueText: optionText(SORTS, ui.filters.sort), options: SORTS, open: ui.dropdown === "sort", labelPrefix: "Sort", width: "w-200" })}
  </section>`;
  const grid = products.length
    ? `<section class="grid" aria-label="Products">${products.map(productCard).join("")}</section>`
    : `<section class="grid-empty" aria-label="Products">
        <p>Nothing matches those filters.</p>
        <button type="button" class="btn secondary" data-action="clear-filters" data-label="Clear filters button">Clear filters</button>
      </section>`;
  return `<main class="page">
    <h1 class="page-title">All products</h1>
    ${toolbar}${grid}
  </main>`;
}

// The colour and size a product page currently shows; defaults to the first
// colour and the first size that is still in stock.
export function productChoiceFor(ui, product) {
  let choice = ui.productChoices[product.id];
  if (!choice) {
    const firstAvailable = product.sizes.find((s) => s.inStock);
    choice = {
      color: product.colors[0].name,
      size: (firstAvailable ?? product.sizes[0]).name,
      qty: 1,
    };
    ui.productChoices[product.id] = choice;
  }
  const size = product.sizes.find((s) => s.name === choice.size);
  if (!size || !size.inStock) {
    const fallback = product.sizes.find((s) => s.inStock);
    choice.size = (fallback ?? product.sizes[0]).name;
  }
  return choice;
}

function renderProduct(view, ui, id) {
  const product = view.products.find((p) => p.id === id);
  if (!product) return noticePage("We couldn't find that product.", "Back to all products");
  const choice = productChoiceFor(ui, product);
  const allSoldOut = product.sizes.every((s) => !s.inStock);
  const chosenColor = product.colors.find((c) => c.name === choice.color) ?? product.colors[0];
  return `<main class="page product-page">
    <a class="back-link" href="#/" data-label="Back to all products link">${backArrow} All products</a>
    <div class="product-layout">
      <div class="product-art">${art(product.category, chosenColor.hex)}</div>
      <div class="product-info">
        <span class="card-category">${esc(product.category)}</span>
        <h1>${esc(product.name)}</h1>
        <p class="product-price">${money(product.price)}</p>
        <p class="product-description">${esc(product.description)}</p>
        <div class="choice-group">
          <span class="choice-label">Colour: <strong>${esc(choice.color)}</strong></span>
          <div class="swatches" role="group" aria-label="Colour">
            ${product.colors
              .map(
                (color) => `<button type="button" class="swatch${color.name === choice.color ? " selected" : ""}" style="background:${esc(color.hex)}" data-action="choose-color" data-value="${esc(color.name)}" data-label="${esc(`${color.name} colour swatch`)}" aria-pressed="${color.name === choice.color}" title="${esc(color.name)}"></button>`,
              )
              .join("")}
          </div>
        </div>
        <div class="choice-group">
          <span class="choice-label">Size</span>
          <div class="sizes" role="group" aria-label="Size">
            ${product.sizes
              .map((size) => {
                const selected = size.name === choice.size;
                if (!size.inStock) {
                  return `<button type="button" class="size soldout" disabled data-label="${esc(`Size ${size.name} button, sold out`)}">${esc(size.name)}<span class="size-tag">Sold out</span></button>`;
                }
                return `<button type="button" class="size${selected ? " selected" : ""}" data-action="choose-size" data-value="${esc(size.name)}" data-label="${esc(`Size ${size.name} button`)}" aria-pressed="${selected}">${esc(size.name)}</button>`;
              })
              .join("")}
          </div>
        </div>
        ${allSoldOut
          ? `<p class="soldout-note">This item is currently sold out.</p>`
          : `<div class="buy-row">
              ${stepper({ scope: "product", qty: choice.qty })}
              <button type="button" class="btn primary add-to-cart" data-action="add-to-cart" data-label="Add to cart button">Add to cart</button>
            </div>`}
      </div>
    </div>
  </main>`;
}

function renderCartLine(view, line, index) {
  const product = view.products.find((p) => p.id === line.productId);
  return `<div class="cart-line">
    <span class="line-art">${product ? lineArt(view, line) : ""}</span>
    <span class="line-info">
      <span class="line-name">${esc(line.name)}</span>
      <span class="line-meta">${esc(line.color)} · ${esc(line.size)}</span>
      ${stepper({ scope: "cart", index, qty: line.qty, name: line.name, small: true })}
    </span>
    <span class="line-right">
      <span class="line-total">${money(line.lineTotal)}</span>
      <button type="button" class="icon-button" data-action="remove-line" data-index="${index}" data-label="${esc(`Remove ${line.name} from cart button`)}">${trashIcon}</button>
    </span>
  </div>`;
}

function renderPromoArea(view, ui) {
  if (view.promo) {
    return `<div class="promo-applied">
      <span>Code <strong>${esc(view.promo)}</strong> applied</span>
      <button type="button" class="link-button" data-action="clear-promo" data-label="Remove promo code button">Remove</button>
    </div>`;
  }
  return `<div class="promo-row">
    <input type="text" class="text-input promo-input" data-field="promo" data-label="Promo code input" placeholder="Promo code" value="${esc(ui.promoDraft)}" autocomplete="off">
    <button type="button" class="btn secondary" data-action="apply-promo" data-label="Apply promo code button">Apply</button>
  </div>
  ${view.promoError ? `<p class="field-error show">${esc(view.promoError)}</p>` : ""}`;
}

function renderDrawer(view, ui) {
  const summary = view.cartSummary;
  const body = view.cart.length
    ? `<div class="drawer-lines" data-scroll="drawer-lines">${view.cart.map((line, i) => renderCartLine(view, line, i)).join("")}</div>
    <div class="drawer-foot">
      ${renderPromoArea(view, ui)}
      <dl class="summary">
        <div><dt>Subtotal</dt><dd>${money(summary.subtotal)}</dd></div>
        ${summary.discount ? `<div class="discount-row"><dt>Discount (${esc(view.promo)})</dt><dd>−${money(summary.discount)}</dd></div>` : ""}
        <div class="summary-total"><dt>Total</dt><dd>${money(summary.total)}</dd></div>
      </dl>
      <button type="button" class="btn primary wide" data-action="goto-checkout" data-label="Checkout button">Checkout</button>
    </div>`
    : `<div class="drawer-empty">
        <p>Your cart is empty.</p>
        <button type="button" class="btn secondary" data-action="close-drawer" data-label="Continue shopping button">Continue shopping</button>
      </div>`;
  return `<div class="drawer-backdrop" data-action="close-drawer" aria-hidden="true"></div>
  <aside class="drawer" role="dialog" aria-modal="true" aria-label="Shopping cart">
    <div class="drawer-head">
      <h2>Your cart${summary.itemCount ? ` <span class="head-count">(${summary.itemCount})</span>` : ""}</h2>
      <button type="button" class="icon-button" data-action="close-drawer" data-label="Close cart button">${closeIcon}</button>
    </div>
    ${body}
  </aside>`;
}

function renderOrder(view, id) {
  const order = view.orders.find((o) => o.id === id);
  if (!order) return noticePage("We couldn't find that order.", "Back to the shop");
  const delivery = view.deliveries.find((d) => d.id === order.delivery);
  return `<main class="page order-page">
    <div class="order-card">
      <div class="order-check">${checkCircleIcon}</div>
      <h1>Thank you — your order is confirmed</h1>
      <p class="order-meta">Order <strong>${esc(order.id)}</strong> · placed ${esc(formatDate(order.placedAt))}</p>
      <section class="order-section">
        <h2>Items</h2>
        <ul class="order-items">
          ${order.items
            .map(
              (item) => `<li>
                <span class="item-name">${esc(item.name)} <span class="item-qty">×${item.qty}</span></span>
                <span class="item-meta">${esc(item.color)} · ${esc(item.size)}</span>
                <span class="item-total">${money(item.lineTotal)}</span>
              </li>`,
            )
            .join("")}
        </ul>
      </section>
      <section class="order-section">
        <h2>Totals</h2>
        <dl class="summary">
          <div><dt>Subtotal</dt><dd>${money(order.subtotal)}</dd></div>
          ${order.discount ? `<div class="discount-row"><dt>Discount</dt><dd>−${money(order.discount)}</dd></div>` : ""}
          <div><dt>${esc(delivery ? delivery.label : "Delivery")}</dt><dd>${order.deliveryCost ? money(order.deliveryCost) : "Free"}</dd></div>
          <div class="summary-total"><dt>Total</dt><dd>${money(order.total)}</dd></div>
        </dl>
      </section>
      <section class="order-section">
        <h2>${order.delivery === "pickup" ? "Pickup details" : "Delivery details"}</h2>
        <address>${esc(order.name)}<br>${esc(order.address)}<br>${esc(order.city)}, ${esc(order.state)} ${esc(order.zip)}</address>
        ${delivery ? `<p class="order-delivery-method">${esc(delivery.detail)}</p>` : ""}
        <p class="order-email">A confirmation is on its way to ${esc(order.email)}</p>
      </section>
      ${order.giftMessage ? `<section class="order-section"><h2>Gift message</h2><p class="gift-note">“${esc(order.giftMessage)}”</p></section>` : ""}
      <a class="btn primary wide" href="#/" data-label="Continue shopping link">Continue shopping</a>
    </div>
  </main>`;
}

export function noticePage(message, linkText) {
  return `<main class="page notice-page">
    <div class="notice-card">
      <h1>${esc(message)}</h1>
      <a class="btn primary" href="#/" data-label="${esc(`${linkText} link`)}">${esc(linkText)}</a>
    </div>
  </main>`;
}

function renderFooter() {
  return `<footer class="site-footer">
    <p><strong>Fern &amp; Field</strong> — garden and home goods, grown with care.</p>
    <p>Open Monday to Saturday, 9 to 6 · 12 Meadow Lane</p>
  </footer>`;
}

export function renderApp(ui) {
  const view = ui.view;
  if (!view) return `<div class="loading">Fern &amp; Field</div>`;
  const route = ui.route;
  let main;
  if (route.name === "product") main = renderProduct(view, ui, route.id);
  else if (route.name === "checkout") main = renderCheckout(ui, view);
  else if (route.name === "order") main = renderOrder(view, route.id);
  else main = renderGrid(view, ui);
  return `${renderHeader(view, ui)}${main}${renderFooter()}${ui.drawerOpen ? renderDrawer(view, ui) : ""}${ui.dialogOpen ? renderDialog(ui, view) : ""}`;
}