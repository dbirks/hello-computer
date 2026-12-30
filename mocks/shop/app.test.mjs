import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import {
  DELIVERY_RATES,
  MAX_QTY,
  cartTotals,
  createLateBarTracker,
  initialState,
  LATE_BAR_DELAY_MS,
  reduce,
  view,
} from "./app.mjs";
import { renderApp } from "./page-render.js";

const mug = { productId: "camp-mug", color: "Cream", size: "300 ml" };
const towels = { productId: "tea-towels", color: "Ecru", size: "Standard" };

function deepFreeze(value) {
  if (value && typeof value === "object" && !Object.isFrozen(value)) {
    Object.freeze(value);
    for (const inner of Object.values(value)) deepFreeze(inner);
  }
  return value;
}

function seededCart() {
  return { ...mug, qty: 2 };
}

// ---------------------------------------------------------------- initialState

test("initialState invents at least 18 well-formed products", () => {
  const state = initialState({});
  assert.ok(state.products.length >= 18, `expected >= 18 products, got ${state.products.length}`);
  const ids = new Set();
  for (const p of state.products) {
    assert.equal(typeof p.id, "string");
    assert.ok(p.id && !ids.has(p.id), `duplicate or empty id: ${p.id}`);
    ids.add(p.id);
    assert.ok(p.name && typeof p.name === "string");
    assert.ok(p.category && typeof p.category === "string");
    assert.ok(Number.isInteger(p.price) && p.price > 0, `${p.id}: price must be positive integer cents`);
    assert.ok(Array.isArray(p.colors) && p.colors.length > 0, `${p.id}: needs colours`);
    for (const c of p.colors) assert.ok(c.name && /^#[0-9a-f]{6}$/i.test(c.hex));
    assert.ok(Array.isArray(p.sizes) && p.sizes.length > 0, `${p.id}: needs sizes`);
    for (const s of p.sizes) {
      assert.ok(s.name && typeof s.name === "string");
      assert.equal(typeof s.inStock, "boolean");
    }
  }
  // Some sizes must be sold out, otherwise the disabled-size UI is never exercised.
  const anySoldOut = state.products.some((p) => p.sizes.some((s) => !s.inStock));
  assert.ok(anySoldOut, "expected at least one sold-out size");
  assert.deepEqual(state.cart, []);
  assert.equal(state.promo, null);
  assert.deepEqual(state.orders, []);
  assert.deepEqual(state.log, []);
});

test("initialState tolerates missing or junk options", () => {
  for (const options of [undefined, null, 42, "nope", { cart: "nope", outOfStock: "nope" }]) {
    const state = initialState(options);
    assert.deepEqual(state.cart, []);
    assert.ok(state.products.length >= 18);
  }
});

test("options.cart seeds the cart, dropping junk and merging duplicates", () => {
  const state = initialState({
    cart: [
      seededCart(),
      { ...mug, qty: 3 }, // same item -> merged to 5
      { productId: "ghost", color: "Cream", size: "300 ml", qty: 1 }, // unknown product
      { productId: "camp-mug", color: "Unicorn", size: "300 ml", qty: 1 }, // unknown colour
      { productId: "camp-mug", color: "Cream", size: "450 ml", qty: 1 }, // sold-out size
      { productId: "tea-towels", color: "Ecru", size: "Standard", qty: 99 }, // clamped to MAX_QTY
      null,
      7,
    ],
  });
  assert.deepEqual(state.cart, [
    { ...mug, qty: 5 },
    { ...towels, qty: MAX_QTY },
  ]);
});

test("options.outOfStock marks every size of those products as sold out", () => {
  const state = initialState({
    outOfStock: ["willow-planter", "ghost-product"],
    cart: [{ productId: "willow-planter", color: "Sage", size: "Small", qty: 1 }],
  });
  const willow = state.products.find((p) => p.id === "willow-planter");
  assert.ok(willow.sizes.every((s) => !s.inStock));
  // A seeded line for a now-sold-out size is dropped.
  assert.deepEqual(state.cart, []);
  // Products not listed keep their stock.
  const mugProduct = state.products.find((p) => p.id === "camp-mug");
  assert.ok(mugProduct.sizes.some((s) => s.inStock));
});

test("initialState never shares mutable data with the module constants", () => {
  const a = initialState({});
  const b = initialState({});
  assert.notEqual(a.products, b.products);
  assert.notEqual(a.products[0].sizes, b.products[0].sizes);
  a.products[0].name = "mutated";
  assert.notEqual(b.products[0].name, "mutated");
});
// ------------------------------------------------------------------- reduce

test("addToCart adds a line, merges the same item and clamps quantity", () => {
  let state = initialState({});
  state = reduce(state, { type: "addToCart", ...mug, qty: 2 });
  assert.deepEqual(state.cart, [{ ...mug, qty: 2 }]);
  state = reduce(state, { type: "addToCart", ...mug, qty: MAX_QTY + 5 });
  assert.deepEqual(state.cart, [{ ...mug, qty: MAX_QTY }]); // merged, clamped
  state = reduce(state, { type: "addToCart", ...towels, qty: 1 });
  assert.equal(state.cart.length, 2, "different item becomes its own line");
  // Same product, different colour or size, is a different line.
  state = reduce(state, { type: "addToCart", productId: "camp-mug", color: "Forest", size: "300 ml", qty: 1 });
  assert.equal(state.cart.length, 3);
  assert.ok(state.log.every((entry) => entry.type === "addToCart"));
});

test("addToCart ignores unknown products, colours and sold-out sizes", () => {
  const state = initialState({});
  const junk = [
    { type: "addToCart", productId: "ghost", color: "Cream", size: "300 ml", qty: 1 },
    { type: "addToCart", productId: "camp-mug", color: "Unicorn", size: "300 ml", qty: 1 },
    { type: "addToCart", productId: "camp-mug", color: "Cream", size: "450 ml", qty: 1 },
    { type: "addToCart", productId: "camp-mug", color: "Cream", size: "300 ml" }, // no qty -> 1
    { type: "addToCart", ...mug, qty: "abc" }, // junk qty -> 1
    { type: "addToCart" },
    null,
  ];
  let current = state;
  for (const action of junk.slice(0, 3)) {
    current = reduce(current, action);
    assert.deepEqual(current.cart, [], "junk must not change the cart");
  }
  const withDefaultQty = reduce(state, junk[3]);
  assert.deepEqual(withDefaultQty.cart, [{ ...mug, qty: 1 }]);
  const withJunkQty = reduce(state, junk[4]);
  assert.deepEqual(withJunkQty.cart, [{ ...mug, qty: 1 }]);
  const noAction = reduce(state, junk[5]);
  assert.deepEqual(noAction.cart, [], "addToCart without a product id changes nothing");
  assert.equal(reduce(state, junk[6]), state, "null action returns the same state");
});

test("setCartQty updates an existing line and clamps; removeFromCart removes it", () => {
  let state = reduce(initialState({ cart: [seededCart(), { ...towels, qty: 1 }] }), {
    type: "setCartQty",
    ...mug,
    qty: 4,
  });
  assert.equal(state.cart[0].qty, 4);
  state = reduce(state, { type: "setCartQty", ...mug, qty: 0 });
  assert.equal(state.cart[0].qty, 1, "quantity never drops below 1");
  state = reduce(state, { type: "setCartQty", ...mug, qty: 999 });
  assert.equal(state.cart[0].qty, MAX_QTY);
  // Unknown line: cart untouched.
  const untouched = reduce(state, { type: "setCartQty", ...towels, productId: "ghost", qty: 3 });
  assert.deepEqual(untouched.cart, state.cart);
  state = reduce(state, { type: "removeFromCart", ...mug });
  assert.deepEqual(state.cart.map((l) => l.productId), ["tea-towels"]);
  assert.deepEqual(reduce(state, { type: "removeFromCart", ...mug }).cart, state.cart, "removing twice is a no-op");
});

test("applyPromo accepts FERN10, rejects LEAF20 and unknown codes with their own errors", () => {
  const state = initialState({ cart: [seededCart()] });
  const applied = reduce(state, { type: "applyPromo", code: "fern10" }); // case-insensitive
  assert.equal(applied.promo, "FERN10");
  assert.equal(applied.promoError, null);
  const again = reduce(applied, { type: "applyPromo", code: "FERN10" });
  assert.equal(again.promo, "FERN10");
  assert.equal(again.promoError, null, "re-applying the same code is not an error");

  const expired = reduce(state, { type: "applyPromo", code: "LEAF20" });
  assert.equal(expired.promo, null);
  assert.match(expired.promoError, /LEAF20/);
  assert.match(expired.promoError, /expired/i);

  const unknown = reduce(state, { type: "applyPromo", code: "SUN50" });
  assert.equal(unknown.promo, null);
  assert.match(unknown.promoError, /SUN50/);
  assert.match(unknown.promoError, /not a valid/i);

  const empty = reduce(state, { type: "applyPromo", code: "   " });
  assert.match(empty.promoError, /enter a promo code/i);
  assert.match(reduce(state, { type: "applyPromo" }).promoError, /enter a promo code/i);
});

test("clearPromo removes the code and any error", () => {
  let state = reduce(initialState({}), { type: "applyPromo", code: "LEAF20" });
  assert.ok(state.promoError);
  state = reduce(state, { type: "applyPromo", code: "FERN10" });
  assert.equal(state.promo, "FERN10");
  state = reduce(state, { type: "clearPromo" });
  assert.equal(state.promo, null);
  assert.equal(state.promoError, null);
});

test("placeOrder records the order with money maths and clears cart and promo", () => {
  const order = {
    email: " customer@example.org ",
    name: "Rowan Fields",
    address: "9 Copper Beech Way",
    city: "Bristol",
    state: "Vermont",
    zip: "05401",
    delivery: "express",
    giftMessage: "Happy birthday!",
  };
  // 1399*2 + 1799 = 4597, FERN10 -> 460 off, express adds 1200.
  let state = initialState({ cart: [{ ...mug, qty: 2 }, { ...towels, qty: 1 }] });
  state = reduce(state, { type: "applyPromo", code: "FERN10" });
  const placed = reduce(state, { type: "placeOrder", ...order });
  assert.equal(placed.orders.length, 1);
  const saved = placed.orders[0];
  assert.equal(saved.id, "FF-1001");
  assert.equal(saved.placedAt, "2026-12-21");
  assert.equal(saved.email, "customer@example.org"); // trimmed
  assert.equal(saved.subtotal, 4597);
  assert.equal(saved.discount, 460);
  assert.equal(saved.deliveryCost, 1200);
  assert.equal(saved.total, 4597 - 460 + 1200);
  assert.equal(saved.giftMessage, "Happy birthday!");
  assert.deepEqual(saved.items.map((i) => [i.productId, i.qty, i.unitPrice, i.lineTotal]), [
    ["camp-mug", 2, 1399, 2798],
    ["tea-towels", 1, 1799, 1799],
  ]);
  assert.deepEqual(placed.cart, []);
  assert.equal(placed.promo, null);

  // A second order (after restocking) gets the next id.
  const restocked = reduce(placed, { type: "addToCart", ...towels, qty: 1 });
  const second = reduce(restocked, { type: "placeOrder", ...order, delivery: "standard", giftMessage: "" });
  assert.equal(second.orders.length, 2);
  assert.equal(second.orders[1].id, "FF-1002");
  assert.equal(second.orders[1].total, 1799);
  assert.equal(second.orders[1].giftMessage, "");
});

test("placeOrder refuses junk: missing fields, unknown delivery, empty cart", () => {
  const state = initialState({ cart: [seededCart()] });
  const full = {
    email: "a@b.org", name: "N", address: "A", city: "C", state: "Vermont", zip: "05401", delivery: "standard",
  };
  for (const field of Object.keys(full)) {
    const junk = { ...full };
    delete junk[field];
    assert.deepEqual(reduce(state, { type: "placeOrder", ...junk }).orders, [], `missing ${field} must be refused`);
    assert.equal(reduce(state, { type: "placeOrder", ...junk, [field]: "   " }).orders.length, 0);
  }
  assert.deepEqual(reduce(state, { type: "placeOrder", ...full, delivery: "rocket" }).orders, []);
  assert.deepEqual(reduce(initialState({}), { type: "placeOrder", ...full }).orders, [], "empty cart must be refused");
});

test("unknown actions return the state unchanged, by reference", () => {
  const state = initialState({ cart: [seededCart()] });
  for (const action of [
    { type: "teleport" },
    { type: "addToCartt" },
    {},
    null,
    undefined,
    "addToCart",
    42,
    [],
  ]) {
    assert.equal(reduce(state, action), state, `expected unchanged state for ${JSON.stringify(action)}`);
  }
});

test("reduce is pure: frozen input never throws and is never mutated", () => {
  const state = deepFreeze(initialState({ cart: [seededCart()] }));
  const before = JSON.stringify(state);
  const actions = [
    { type: "addToCart", ...mug, qty: 1 },
    { type: "setCartQty", ...mug, qty: 3 },
    { type: "removeFromCart", ...mug },
    { type: "applyPromo", code: "FERN10" },
    { type: "applyPromo", code: "LEAF20" },
    { type: "clearPromo" },
    { type: "placeOrder", email: "a@b.org", name: "N", address: "A", city: "C", state: "Vermont", zip: "05401", delivery: "pickup", giftMessage: "" },
    { type: "unknown" },
  ];
  let current = state;
  for (const action of actions) {
    current = reduce(current, action);
    assert.ok(current && typeof current === "object");
  }
  assert.equal(JSON.stringify(state), before, "input state must not change");
});

test("reduce is deterministic: same input and action give the same result", () => {
  const state = initialState({});
  const action = { type: "addToCart", ...mug, qty: 1 };
  assert.deepEqual(reduce(state, action), reduce(state, action));
});

// ---------------------------------------------------------------------- view

test("view leaves out the log and describes everything the page needs", () => {
  let state = initialState({ cart: [seededCart()] });
  state = reduce(state, { type: "applyPromo", code: "FERN10" });
  state = reduce(state, {
    type: "placeOrder",
    email: "a@b.org", name: "N", address: "A", city: "C", state: "Vermont", zip: "05401",
    delivery: "standard", giftMessage: "",
  });
  const v = view(state);
  assert.equal("log" in v, false, "view must not expose the log");
  assert.equal(JSON.stringify(v).includes('"log"'), false);
  assert.deepEqual(Object.keys(v).sort(), [
    "barsShown", "cart", "cartSummary", "categories", "deliveries", "lateBar", "layout", "orders",
    "products", "promo", "promoError", "slow", "surprise",
  ]);
  // Cart lines arrive enriched with name and money so the page never does maths.
  assert.equal(v.cart.length, 0, "the order emptied the cart");
  assert.equal(v.orders.length, 1);
  assert.equal(v.orders[0].items[0].name, "Enamel Camp Mug");
  assert.deepEqual(v.cartSummary, { itemCount: 0, subtotal: 0, discount: 0, total: 0 });
  assert.equal(v.promo, null);
  assert.equal(v.promoError, null);
  assert.ok(v.categories.length >= 3);
  assert.deepEqual(v.deliveries.map((d) => d.id), DELIVERY_RATES.map((d) => d.id));

  const withCart = view(initialState({ cart: [{ ...mug, qty: 2 }, { ...towels, qty: 1 }] }));
  assert.deepEqual(withCart.cartSummary, { itemCount: 3, subtotal: 4597, discount: 0, total: 4597 });
  assert.deepEqual(withCart.cart[0], { ...mug, qty: 2, name: "Enamel Camp Mug", unitPrice: 1399, lineTotal: 2798 });
});

test("view exposes promo errors so the page can show them", () => {
  const state = reduce(initialState({}), { type: "applyPromo", code: "LEAF20" });
  assert.match(view(state).promoError, /expired/i);
});

// --------------------------------------------------------------------- money

test("cartTotals does the money maths, including rounding on 10% off", () => {
  const state = initialState({});
  // 3599 + 1399 = 4998; 10% is 499.8, which rounds to 500.
  const cart = [
    { productId: "willow-planter", color: "Sage", size: "Small", qty: 1 },
    { ...mug, qty: 1 },
  ];
  assert.deepEqual(cartTotals(cart, state.products, null), { subtotal: 4998, discount: 0, total: 4998 });
  assert.deepEqual(cartTotals(cart, state.products, "FERN10"), { subtotal: 4998, discount: 500, total: 4498 });
  // An unknown promo code never discounts.
  assert.deepEqual(cartTotals(cart, state.products, "SUN50"), { subtotal: 4998, discount: 0, total: 4998 });
  assert.deepEqual(cartTotals([], state.products, "FERN10"), { subtotal: 0, discount: 0, total: 0 });
});

test("delivery rates are unique, ordered and cost in integer cents", () => {
  const ids = new Set();
  for (const d of DELIVERY_RATES) {
    assert.ok(!ids.has(d.id));
    ids.add(d.id);
    assert.ok(Number.isInteger(d.cost) && d.cost >= 0);
    assert.ok(d.label && d.detail);
  }
});

test("the app module contains no clock and no randomness", () => {
  const source = readFileSync(fileURLToPath(new URL("./app.mjs", import.meta.url)), "utf8");
  assert.equal(/Date\.now|new Date|Math\.random|performance\.now/.test(source), false);
});

// --- demo options: slow, layout, surprise (off by default) --------------------------------

const DEMO_MUG = { productId: "camp-mug", color: "Forest", size: "300 ml", qty: 1 };

test("demo options are off by default", () => {
  const state = initialState({});
  assert.equal(state.slow, 0);
  assert.equal(state.layout, "default");
  assert.equal(state.surpriseAt, null);
  assert.equal(state.surprise, null);
});

test("demo options validate: slow clamps to 0..1500, layout only accepts alt, surprise a positive integer", () => {
  assert.equal(initialState({ slow: 900 }).slow, 900);
  assert.equal(initialState({ slow: 5000 }).slow, 1500, "slow caps at 1500");
  assert.equal(initialState({ slow: -10 }).slow, 0);
  assert.equal(initialState({ slow: "soon" }).slow, 0);
  assert.equal(initialState({ layout: "alt" }).layout, "alt");
  assert.equal(initialState({ layout: "wide" }).layout, "default");
  assert.equal(initialState({ surprise: 3 }).surpriseAt, 3);
  assert.equal(initialState({ surprise: 0 }).surpriseAt, null);
  assert.equal(initialState({ surprise: 2.5 }).surpriseAt, null);
  assert.equal(initialState({ surprise: "3" }).surpriseAt, null);
});

test("the surprise notice appears right after the n-th action, once, and stays gone after dismissal", () => {
  let state = initialState({ surprise: 2 });
  state = reduce(state, { type: "addToCart", ...DEMO_MUG });
  assert.equal(state.surprise, null, "not after one action");
  state = reduce(state, { type: "applyPromo", code: "FERN10" });
  assert.ok(state.surprise, "the notice is up after the second action");
  assert.equal(typeof state.surprise.text, "string");
  assert.ok(state.surprise.text.length > 0);
  state = reduce(state, { type: "dismissSurprise" });
  assert.equal(state.surprise, null, "dismissal clears it");
  state = reduce(state, { type: "addToCart", ...DEMO_MUG });
  assert.equal(state.surprise, null, "it never comes back");
  // Dismissing without a notice leaves the cart and the promo alone.
  const before = state;
  const after = reduce(state, { type: "dismissSurprise" });
  assert.equal(after.surprise, null);
  assert.deepEqual(after.cart, before.cart);
  assert.equal(after.promo, before.promo);
});

test("the view carries slow, layout and the surprise notice, and reduce stays pure", () => {
  const seed = initialState({ slow: 400, layout: "alt", surprise: 1 });
  const frozenSeed = JSON.stringify(seed);
  const v0 = view(seed);
  assert.equal(v0.slow, 400);
  assert.equal(v0.layout, "alt");
  assert.equal(v0.surprise, null);
  const state = reduce(seed, { type: "addToCart", ...DEMO_MUG });
  assert.equal(JSON.stringify(seed), frozenSeed, "the input state was not touched");
  const v1 = view(state);
  assert.ok(v1.surprise);
  assert.equal(v1.surprise.text, state.surprise.text);
});

// --- demo option: late_bar (off by default) --------------------------------

// A fake clock for the tracker: it records scheduled callbacks instead of
// waiting, so the tests drive time by hand.
function fakeTimers() {
  const scheduled = new Map();
  let nextId = 1;
  return {
    set(fn, ms) {
      const id = nextId++;
      scheduled.set(id, { fn, ms });
      return id;
    },
    clear(id) {
      scheduled.delete(id);
    },
    fireLast() {
      const ids = [...scheduled.keys()];
      if (ids.length === 0) return;
      const id = ids[ids.length - 1];
      const entry = scheduled.get(id);
      scheduled.delete(id);
      entry.fn();
    },
    delays() {
      return [...scheduled.values()].map((e) => e.ms);
    },
    pending() {
      return scheduled.size;
    },
  };
}

// The shop's whole page is one string builder, so the "same HTML" check can
// render the grid with and without the option.
function gridHtml(state) {
  return renderApp({
    view: view(state),
    route: { name: "grid" },
    drawerOpen: false,
    dialogOpen: false,
    dropdown: null,
    filters: { category: "all", price: "any", sort: "featured", search: "" },
    productChoices: {},
    promoDraft: "",
    checkout: {
      fields: { email: "", name: "", address: "", city: "", state: "", zip: "" },
      delivery: "standard",
      gift: false,
      giftMessage: "",
      errors: {},
    },
  });
}

test("late_bar is off by default and only accepts whole numbers 1 to 5", () => {
  const plain = initialState({});
  assert.equal(plain.lateBar, 0);
  assert.equal(plain.barsShown, 0);
  for (const junk of [0, -1, 6, 2.5, "3", null, undefined, {}, true]) {
    assert.deepEqual(initialState({ late_bar: junk }), plain, `late_bar ${String(junk)} must stay off`);
  }
  for (const n of [1, 2, 3, 4, 5]) {
    assert.equal(initialState({ late_bar: n }).lateBar, n);
  }
});

test("with the option off the state and the rendered page are exactly as before", () => {
  const plain = initialState({});
  const on = initialState({ late_bar: 3 });
  assert.equal(gridHtml(on), gridHtml(plain), "the option must not touch the page markup");
  assert.ok(!gridHtml(on).includes("late-bar"), "the bar is page-side, never in the page");
  assert.deepEqual(view(on).lateBar, 3);
  assert.equal(view(on).barsShown, 0);
});

test("at most N bars appear, each 1100 ms after the view was drawn", () => {
  assert.equal(LATE_BAR_DELAY_MS, 1100);
  const timers = fakeTimers();
  let shows = 0;
  const tracker = createLateBarTracker(timers.set, timers.clear);
  for (let i = 0; i < 7; i += 1) {
    assert.equal(timers.delays().every((ms) => ms === 1100), true);
    tracker.viewChanged(3, () => {
      shows += 1;
    });
    timers.fireLast(); // let the bar appear before the next view change
  }
  assert.equal(shows, 3, "only the first three view changes get a bar");
  assert.equal(timers.pending(), 0);
});

test("a view change before the timer cancels that bar without counting it", () => {
  const timers = fakeTimers();
  let shows = 0;
  const tracker = createLateBarTracker(timers.set, timers.clear);
  tracker.viewChanged(3, () => {
    shows += 1;
  });
  assert.equal(timers.pending(), 1, "the first view change schedules one bar");
  tracker.viewChanged(3, () => {
    shows += 1;
  }); // the user changes the view before 1100 ms are over
  assert.equal(timers.pending(), 1, "the cancelled bar is gone, the new one is scheduled");
  timers.fireLast();
  assert.equal(shows, 1, "the cancelled bar never appeared");
  for (let i = 0; i < 4; i += 1) {
    tracker.viewChanged(3, () => {
      shows += 1;
    });
    timers.fireLast();
  }
  assert.equal(shows, 3, "a cancelled bar does not use up one of the three");
});

test("a late bar appearance touches only barsShown and is not a user action", () => {
  const mug = { productId: "camp-mug", color: "Forest", size: "300 ml", qty: 1 };
  let state = initialState({ late_bar: 3 });
  state = reduce(state, { type: "addToCart", ...mug });
  const before = structuredClone(state);
  const after = reduce(state, { type: "lateBarShown" });
  assert.equal(after.barsShown, before.barsShown + 1);
  assert.equal(after.log.length, before.log.length, "the user action count stays the same");
  delete after.barsShown;
  delete before.barsShown;
  assert.deepEqual(after, before, "no other field changed");
});

test("closing the bar logs a user action and changes nothing else", () => {
  const state = initialState({ late_bar: 3 });
  const after = reduce(state, { type: "closeLateBar" });
  assert.equal(after.log.length, 1);
  assert.equal(after.log[0].type, "closeLateBar");
  assert.equal(after.barsShown, state.barsShown);
  assert.deepEqual(after.cart, state.cart);
  assert.deepEqual(after.orders, state.orders);
  // With the option off there is no bar to close, not even a log entry.
  const plain = initialState({});
  assert.equal(reduce(plain, { type: "closeLateBar" }), plain);
});

test("bar appearances do not count for the surprise option", () => {
  const mug = { productId: "camp-mug", color: "Forest", size: "300 ml", qty: 1 };
  let state = initialState({ late_bar: 3, surprise: 2 });
  state = reduce(state, { type: "addToCart", ...mug });
  state = reduce(state, { type: "lateBarShown" }); // not a user action
  state = reduce(state, { type: "applyPromo", code: "FERN10" }); // the second user action
  assert.ok(state.surprise, "surprise still fires after the second user action");
  assert.equal(state.barsShown, 1);
});

// --- demo option: drop_first (off by default) ----------------------------------------

test("drop_first is off by default and rejects junk values", () => {
  assert.equal(initialState({}).dropFirst, null);
  assert.equal(initialState({ drop_first: 42 }).dropFirst, null);
  assert.equal(initialState({ drop_first: "addToCart" }).dropFirst, "addToCart");
  assert.equal(initialState({ drop_first: "not_an_action" }).dropFirst, null);
  assert.equal(initialState({ drop_first: null }).dropFirst, null);
  assert.equal(initialState({ drop_first: ["addToCart"] }).dropFirst, null);
});

test("drop_first drops the first addToCart, the second works, no trace on the page", () => {
  const add = { type: "addToCart", productId: "travel-tin", color: "Cedar", size: "One size", qty: 1 };
  let state = initialState({ drop_first: "addToCart" });
  const viewBefore = view(state);
  state = reduce(state, add);
  // The cart did not grow and the view the page renders is identical.
  assert.deepEqual(state.cart, []);
  assert.deepEqual(view(state), viewBefore);
  assert.equal(state.log.length, 1);
  assert.equal(state.log[0].type, "addToCart");
  assert.equal(state.log[0].dropped, 1);
  assert.equal(view(state).log, undefined);
  state = reduce(state, add);
  assert.equal(state.cart.length, 1);
  assert.equal(state.log.length, 2);
  assert.equal(state.log[1].dropped, undefined);
});

test("drop_first leaves other action types untouched", () => {
  let state = initialState({ drop_first: "addToCart" });
  state = reduce(state, { type: "applyPromo", code: "FERN10" }); // another type works
  assert.equal(state.promo, "FERN10");
  state = reduce(state, { type: "addToCart", ...mug }); // first add: dropped
  assert.deepEqual(state.cart, []);
  state = reduce(state, { type: "addToCart", productId: "travel-tin", color: "Cedar", size: "One size", qty: 1 });
  assert.equal(state.cart.length, 1, "the second add works"); // second add works
});

test("a dropped dismissal still closes the notice it would close", () => {
  // The surprise notice lives in state, so the drop keeps the page looking
  // like a success: the notice closes, the log records the drop.
  let state = initialState({ surprise: 1, drop_first: "dismissSurprise" });
  state = reduce(state, { type: "addToCart", ...mug }); // arms the notice
  assert.ok(state.surprise);
  state = reduce(state, { type: "dismissSurprise" });
  assert.equal(state.surprise, null);
  assert.equal(state.log[state.log.length - 1].dropped, 1);
});
