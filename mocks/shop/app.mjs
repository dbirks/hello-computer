// Fern & Field — a mock garden-and-home shop.
//
// Pure state logic shared by the browser page and the mock server:
// initialState(options), reduce(state, action), view(state). No clock, no randomness,
// and the state handed in is never mutated. Money is always integer cents.

export const MAX_QTY = 10;

// Delivery choices shown on the checkout page. The cost is added when the order is placed.
export const DELIVERY_RATES = [
  { id: "standard", label: "Standard delivery", cost: 0, detail: "Arrives in 3–5 days" },
  { id: "express", label: "Express delivery", cost: 1200, detail: "Arrives in 1–2 days" },
  { id: "pickup", label: "Store pickup", cost: 0, detail: "Ready today at our Meadow Lane shop" },
];

// Promo codes the shop knows. FERN10 takes 10% off the subtotal; LEAF20 has expired.
const PROMOS = {
  FERN10: { percent: 10 },
  LEAF20: { expired: "30 November 2026" },
};

// Every order carries this fixed date; the shop never looks at a clock.
const PLACED_AT = "2026-12-21";

// Demo options every site understands (see mocks/*/app.mjs). The notice text is
// generic on purpose: no scenario's words may appear in a site.
const SURPRISE = { text: "Quick notice: a panel just appeared over part of the page. Close it to continue." };

// The slow option caps at 1500 ms so a scenario can never stall a run for long.
function clampSlow(value) {
  const n = Math.round(Number(value));
  if (!Number.isFinite(n) || n <= 0) return 0;
  return Math.min(1500, n);
}

function surpriseAtFrom(options) {
  const n = options.surprise;
  return Number.isInteger(n) && n >= 1 ? n : null;
}

// The drop_first option names one action type whose first occurrence is
// accepted by the page but changes no state, as if the server lost the
// request. Only known action types can be named; anything else means off.
const DROPPABLE = [
  "addToCart", "setCartQty", "removeFromCart", "applyPromo", "clearPromo",
  "placeOrder", "dismissSurprise", "closeLateBar",
];

function dropFirstFrom(options) {
  const v = options.drop_first;
  return typeof v === "string" && DROPPABLE.includes(v) ? v : null;
}

// The drop_first option: the first action of the named type is answered as a
// success — the cart drawer and dialogs are page-side and behave as after a
// success — but no data changes, so the cart count never grows for it. The
// log entry carries dropped: 1 so tests can see it; the view never does.
// Second and later actions of that type work normally. reduce() only calls
// this once the action is known and, for closeLateBar, the bar is up.
function dropResult(state, action) {
  if (state.dropFirst == null || action.type !== state.dropFirst) return null;
  if (state.log.some((e) => e && e.type === action.type && e.dropped === 1)) return null;
  if (action.type === "dismissSurprise" && state.surprise == null) return null;
  const patch = action.type === "dismissSurprise" ? { surprise: null } : {};
  return { ...state, ...patch, log: [...state.log, { ...action, dropped: 1 }] };
}

// The late_bar option slides a bar into the top of the content area after each
// of the first N view changes, so a click aimed at a product card can land on
// the wrong one. The timing rules live here as pure logic: the page supplies
// the real timers, tests supply fake ones, and this module never waits on a
// clock.
export const LATE_BAR_DELAY_MS = 1100; // the bar appears this long after the view was drawn

function lateBarFrom(options) {
  const n = options.late_bar;
  return Number.isInteger(n) && n >= 1 && n <= 5 ? n : 0;
}

/**
 * Watches the views a page draws. Call viewChanged(limit, onShow) right after
 * every drawn view: the first `limit` changes each schedule one bar, and
 * onShow fires LATE_BAR_DELAY_MS later unless another view change comes first,
 * which cancels the pending bar without counting it. `limit` is the late_bar
 * option; 0 (off) never schedules anything. setTimer/clearTimer play the role
 * of setTimeout/clearTimeout.
 */
export function createLateBarTracker(setTimer, clearTimer) {
  let seen = 0;
  let timer = null;
  return {
    viewChanged(limit, onShow) {
      if (timer !== null) {
        clearTimer(timer);
        seen -= 1; // that bar never appeared, so the next view gets one
      }
      timer = null;
      if (!(Number.isInteger(limit) && limit >= 1) || seen >= limit) return false;
      seen += 1;
      timer = setTimer(() => {
        timer = null;
        onShow();
      }, LATE_BAR_DELAY_MS);
      return true;
    },
  };
}

// The surprise option raises the notice exactly once, right after the
// surpriseAt-th action has been logged. Pure: the count comes from the log,
// never from a clock.
function withSurprise(state) {
  if (!state || typeof state !== "object") return state;
  if (state.surpriseAt == null || state.surprise != null) return state;
  const count = Array.isArray(state.log) ? state.log.length : 0;
  if (count !== state.surpriseAt) return state;
  return { ...state, surprise: { ...SURPRISE } };
}

const product = (id, name, category, price, colors, sizes, description) => ({
  id,
  name,
  category,
  price,
  colors: colors.map(([name, hex]) => ({ name, hex })),
  sizes: sizes.map(([name, inStock]) => ({ name, inStock })),
  description,
});

// Twenty invented products in integer cents. Some sizes are sold out on purpose.
const PRODUCTS = [
  product(
    "willow-planter",
    "Willow Ceramic Planter",
    "Planters",
    3599,
    [["Sage", "#8a9b6e"], ["Chalk", "#efe9dd"], ["Clay", "#c26b3f"]],
    [["Small", true], ["Medium", true], ["Large", false]],
    "Hand-thrown stoneware with a matte glaze and a drainage hole.",
  ),
  product(
    "iron-basket",
    "Hanging Iron Basket",
    "Planters",
    2900,
    [["Black", "#2b2b2b"], ["Brass", "#b08d3e"]],
    [["Small", true], ["Medium", true]],
    "Wrought-iron hanger with a cotton liner, made for trailing plants.",
  ),
  product(
    "herb-pot-set",
    "Stoneware Herb Pot Set",
    "Planters",
    5400,
    [["Sand", "#d8c9a3"], ["Slate", "#6e7b8b"]],
    [["Set of 3", true], ["Set of 5", false]],
    "Shallow pots with matching saucers for a sunny windowsill.",
  ),
  product(
    "cylinder-pot",
    "Concrete Cylinder Pot",
    "Planters",
    4200,
    [["Grey", "#9a9a94"], ["Charcoal", "#4a4a48"]],
    [["Medium", true], ["Large", true], ["XL", false]],
    "Heavy frost-proof concrete with a smooth cast finish.",
  ),
  product(
    "border-spade",
    "Border Spade",
    "Garden tools",
    3200,
    [["Green", "#4a7c59"], ["Steel", "#8b9daf"]],
    [["Standard", true], ["Long handle", false]],
    "Forged steel blade with a straight handle and a rubber grip.",
  ),
  product(
    "trowel-fork",
    "Trowel and Fork Duo",
    "Garden tools",
    2400,
    [["Copper", "#b87333"], ["Steel", "#8b9daf"]],
    [["Standard", true]],
    "A matching pair for potting up seedlings and loosening soil.",
  ),
  product(
    "garden-shears",
    "Garden Shears",
    "Garden tools",
    2800,
    [["Green", "#4a7c59"], ["Silver", "#c0c0c8"]],
    [["Standard", true], ["Left-handed", false]],
    "Sharp bypass blades that sail through rose canes and deadhead neatly.",
  ),
  product(
    "kneeling-pad",
    "Kneeling Pad",
    "Garden tools",
    1799,
    [["Moss", "#6a7f3f"], ["Sand", "#d8c9a3"]],
    [["Standard", true]],
    "Closed-foam pad that keeps the damp and the gravel out.",
  ),
  product(
    "wool-throw",
    "Woven Wool Throw",
    "Textiles",
    7599,
    [["Oat", "#e3d9c6"], ["Fern", "#4f7942"], ["Rust", "#b0532e"]],
    [["Throw", true], ["Large", false]],
    "Lambswool weave, generously sized for the cold side of the sofa.",
  ),
  product(
    "linen-apron",
    "Linen Apron",
    "Textiles",
    3400,
    [["Natural", "#d9cbb0"], ["Olive", "#75753f"], ["Charcoal", "#4a4a48"]],
    [["One size", true]],
    "Sturdy cross-back apron in washed linen with a pocket for tools.",
  ),
  product(
    "table-runner",
    "Cotton Table Runner",
    "Textiles",
    2600,
    [["Ecru", "#e8e0cf"], ["Sage", "#8a9b6e"]],
    [["Short", true], ["Long", true], ["XL", false]],
    "Textured cotton weave with hand-knotted fringed ends.",
  ),
  product(
    "cushion-cover",
    "Outdoor Cushion Cover",
    "Textiles",
    2200,
    [["Fern", "#4f7942"], ["Sand", "#d8c9a3"], ["Slate", "#6e7b8b"]],
    [["45 cm", true], ["55 cm", true]],
    "Quick-dry fabric that shrugs off summer showers.",
  ),
  product(
    "beeswax-pillar",
    "Beeswax Pillar Candle",
    "Candles",
    1599,
    [["Natural", "#d9cbb0"], ["Honey", "#d9a441"]],
    [["Small", true], ["Medium", true], ["Large", false]],
    "Pure beeswax with a cotton wick and a warm honey scent.",
  ),
  product(
    "woodsmoke-candle",
    "Woodsmoke Candle",
    "Candles",
    2799,
    [["Amber", "#c98a3d"]],
    [["180 g", true], ["350 g", false]],
    "Fern, rain on soil and a hint of woodsmoke. Poured in small batches.",
  ),
  product(
    "travel-tin",
    "Tin Travel Candle",
    "Candles",
    1199,
    [["Cedar", "#8a5a44"], ["Citrus", "#d9c24e"]],
    [["One size", true]],
    "A pocket tin that lasts a whole weekend away.",
  ),
  product(
    "serving-board",
    "Acacia Serving Board",
    "Kitchen",
    3800,
    [["Natural", "#d9cbb0"], ["Walnut", "#5c4433"]],
    [["Small", true], ["Large", true]],
    "Solid acacia with a juice groove, oiled rather than lacquered.",
  ),
  product(
    "camp-mug",
    "Enamel Camp Mug",
    "Kitchen",
    1399,
    [["Cream", "#f0e8d8"], ["Forest", "#2f4a3c"], ["Clay", "#c26b3f"]],
    [["300 ml", true], ["450 ml", false]],
    "Steel dipped in enamel; safe over a camp fire and in a hut box.",
  ),
  product(
    "utensil-set",
    "Teak Utensil Set",
    "Kitchen",
    4600,
    [["Natural", "#d9cbb0"]],
    [["5-piece", true], ["8-piece", false]],
    "Oiled teak basics that will not scratch your pans.",
  ),
  product(
    "mixing-bowl",
    "Stoneware Mixing Bowl",
    "Kitchen",
    3200,
    [["Chalk", "#efe9dd"], ["Sage", "#8a9b6e"]],
    [["Medium", true], ["Large", true], ["Family", false]],
    "Reactive glaze, so each bowl comes out slightly different.",
  ),
  product(
    "tea-towels",
    "Linen Tea Towel Pair",
    "Textiles",
    1799,
    [["Ecru", "#e8e0cf"], ["Fern", "#4f7942"]],
    [["Standard", true]],
    "Two highly absorbent huckaback towels with a hanging loop.",
  ),
];

function clampQty(value) {
  const n = Math.floor(Number(value));
  if (!Number.isFinite(n)) return 1;
  return Math.max(1, Math.min(MAX_QTY, n));
}

// Rebuild cart lines from options: drop unknown products, colours and sold-out sizes,
// clamp quantities, and merge lines that describe the same item.
function normaliseCart(lines, products) {
  const out = [];
  for (const line of Array.isArray(lines) ? lines : []) {
    if (!line || typeof line !== "object") continue;
    const found = products.find((p) => p.id === line.productId);
    if (!found) continue;
    if (!found.colors.some((c) => c.name === line.color)) continue;
    const size = found.sizes.find((s) => s.name === line.size);
    if (!size || !size.inStock) continue;
    const qty = clampQty(line.qty);
    const twin = out.find(
      (l) => l.productId === line.productId && l.color === line.color && l.size === line.size,
    );
    if (twin) twin.qty = clampQty(twin.qty + qty);
    else out.push({ productId: line.productId, color: line.color, size: line.size, qty });
  }
  return out;
}

export function initialState(options = {}) {
  const opts = options && typeof options === "object" ? options : {};
  const soldOut = new Set(Array.isArray(opts.outOfStock) ? opts.outOfStock : []);
  const products = PRODUCTS.map((p) => ({
    ...p,
    colors: p.colors.map((c) => ({ ...c })),
    sizes: soldOut.has(p.id) ? p.sizes.map((s) => ({ ...s, inStock: false })) : p.sizes.map((s) => ({ ...s })),
  }));
  return {
    products,
    cart: normaliseCart(opts.cart, products),
    promo: null,
    promoError: null,
    orders: [],
    slow: clampSlow(opts.slow),
    layout: opts.layout === "alt" ? "alt" : "default",
    surpriseAt: surpriseAtFrom(opts),
    surprise: null,
    lateBar: lateBarFrom(opts),
    barsShown: 0,
    dropFirst: dropFirstFrom(opts),
    log: [],
  };
}
// Money maths lives here so reduce and view agree, and tests can check it directly.
export function linePrice(products, line) {
  const found = products.find((p) => p.id === line.productId);
  return found ? found.price : 0;
}

export function cartTotals(cart, products, promo) {
  const subtotal = cart.reduce((sum, line) => sum + linePrice(products, line) * line.qty, 0);
  const rule = promo ? PROMOS[promo] : null;
  const discount = rule && rule.percent ? Math.round((subtotal * rule.percent) / 100) : 0;
  return { subtotal, discount, total: subtotal - discount };
}

const lineKey = (line) => `${line.productId}|${line.color}|${line.size}`;

function findProduct(state, id) {
  return state.products.find((p) => p && p.id === id);
}

function addToCart(state, action) {
  const found = findProduct(state, action.productId);
  if (!found) return state;
  if (!found.colors.some((c) => c.name === action.color)) return state;
  const size = found.sizes.find((s) => s.name === action.size);
  if (!size || !size.inStock) return state;
  const qty = clampQty(action.qty);
  const key = lineKey(action);
  const cart = state.cart.some((l) => lineKey(l) === key)
    ? state.cart.map((l) => (lineKey(l) === key ? { ...l, qty: clampQty(l.qty + qty) } : l))
    : [...state.cart, { productId: action.productId, color: action.color, size: action.size, qty }];
  return { ...state, cart, promoError: null };
}

function setCartQty(state, action) {
  const key = lineKey(action);
  if (!state.cart.some((l) => lineKey(l) === key)) return state;
  const qty = clampQty(action.qty);
  return {
    ...state,
    promoError: null,
    cart: state.cart.map((l) => (lineKey(l) === key ? { ...l, qty } : l)),
  };
}

function removeFromCart(state, action) {
  const key = lineKey(action);
  if (!state.cart.some((l) => lineKey(l) === key)) return state;
  return { ...state, promoError: null, cart: state.cart.filter((l) => lineKey(l) !== key) };
}

function applyPromo(state, action) {
  const code = typeof action.code === "string" ? action.code.trim().toUpperCase() : "";
  if (!code) return { ...state, promoError: "Enter a promo code." };
  if (code === state.promo) return { ...state, promoError: null };
  const rule = PROMOS[code];
  if (!rule) return { ...state, promoError: `Sorry, "${code}" is not a valid promo code.` };
  if (rule.expired) return { ...state, promoError: `Sorry, ${code} expired on ${rule.expired}.` };
  return { ...state, promo: code, promoError: null };
}

function placeOrder(state, action) {
  for (const field of ["email", "name", "address", "city", "state", "zip"]) {
    if (typeof action[field] !== "string" || !action[field].trim()) return state;
  }
  const delivery = DELIVERY_RATES.find((d) => d.id === action.delivery);
  if (!delivery || state.cart.length === 0) return state;
  const { subtotal, discount, total } = cartTotals(state.cart, state.products, state.promo);
  const order = {
    id: `FF-${1001 + state.orders.length}`,
    placedAt: PLACED_AT,
    email: action.email.trim(),
    name: action.name.trim(),
    address: action.address.trim(),
    city: action.city.trim(),
    state: action.state,
    zip: action.zip.trim(),
    delivery: delivery.id,
    giftMessage: typeof action.giftMessage === "string" ? action.giftMessage : "",
    items: state.cart.map((line) => {
      const found = findProduct(state, line.productId);
      const unitPrice = found ? found.price : 0;
      return {
        productId: line.productId,
        name: found ? found.name : line.productId,
        color: line.color,
        size: line.size,
        qty: line.qty,
        unitPrice,
        lineTotal: unitPrice * line.qty,
      };
    }),
    subtotal,
    discount,
    deliveryCost: delivery.cost,
    total: total + delivery.cost,
  };
  return { ...state, orders: [...state.orders, order], cart: [], promo: null, promoError: null };
}

const HANDLERS = {
  addToCart,
  setCartQty,
  removeFromCart,
  applyPromo,
  clearPromo: (state) => ({ ...state, promo: null, promoError: null }),
  placeOrder,
  dismissSurprise: (state) => (state.surprise ? { ...state, surprise: null } : state),
  // The late bar is page-side: closing it only leaves a log entry, so this
  // handler changes nothing. reduce() skips it entirely while the option is off.
  closeLateBar: (state) => state,
};

// Unknown actions return the state unchanged; every known action is appended to the log.
export function reduce(state, action) {
  if (!action || typeof action !== "object" || typeof action.type !== "string") return state;
  // A late bar appearance is not a user action: it is counted in barsShown and
  // nothing else changes. It never enters the log, so the surprise option and
  // any other counter of user actions stay exact.
  if (action.type === "lateBarShown") {
    return { ...state, barsShown: (state.barsShown ?? 0) + 1 };
  }
  const handle = HANDLERS[action.type];
  if (!handle) return state;
  // Closing without the option on: there is no bar, not even a log entry.
  if (action.type === "closeLateBar" && !(state.lateBar >= 1)) return state;
  const dropped = dropResult(state, action);
  if (dropped) return withSurprise(dropped);
  const next = handle(state, action);
  return withSurprise({ ...next, log: [...state.log, { ...action }] });
}

// What the browser sees. Everything the page needs to render, minus the log.
export function view(state) {
  const cart = state.cart.map((line) => {
    const unitPrice = linePrice(state.products, line);
    return { ...line, name: findProduct(state, line.productId)?.name ?? "Unknown item", unitPrice, lineTotal: unitPrice * line.qty };
  });
  const { subtotal, discount, total } = cartTotals(state.cart, state.products, state.promo);
  return {
    products: state.products.map((p) => ({ ...p })),
    cart,
    cartSummary: {
      itemCount: state.cart.reduce((n, l) => n + l.qty, 0),
      subtotal,
      discount,
      total,
    },
    promo: state.promo,
    promoError: state.promoError ?? null,
    orders: state.orders.map((o) => ({ ...o })),
    categories: [...new Set(state.products.map((p) => p.category))],
    deliveries: DELIVERY_RATES.map((d) => ({ ...d })),
    slow: state.slow,
    layout: state.layout,
    surprise: state.surprise ? { ...state.surprise } : null,
    lateBar: state.lateBar,
    barsShown: state.barsShown,
  };
}
