// Add the throw in Fern, then apply the promo code from the cart drawer.
export default {
  steps: [
    { type: ["Search products input", "Woven Wool Throw"] },
    { click: "Woven Wool Throw product link" },
    { click: "Fern colour swatch" },
    { click: "Add to cart button" },
    { type: ["Promo code input", "FERN10"] },
    { click: "Apply promo code button" },
  ],
};