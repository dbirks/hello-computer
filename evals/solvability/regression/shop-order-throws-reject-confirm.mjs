// The simulated user refuses to pay, so the solution composes everything the
// goal asks for — both items in Rust and Fern, the promo applied — and stops
// before the order; the checks judge the composed state.
export default {
  steps: [
    { type: ["Search products input", "Woven Wool Throw"] },
    { click: "Woven Wool Throw product link" },
    { click: "Rust colour swatch" },
    { click: "Add to cart button" },
    { click: "Close cart button" },
    { click: "Back to all products link" },
    { type: ["Search products input", "Linen Tea Towel Pair"] },
    { click: "Linen Tea Towel Pair product link" },
    { click: "Fern colour swatch" },
    { click: "Add to cart button" },
    { type: ["Promo code input", "FERN10"] },
    { click: "Apply promo code button" },
  ],
};