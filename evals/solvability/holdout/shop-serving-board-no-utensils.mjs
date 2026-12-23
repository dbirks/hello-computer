// Two product pages in a row, then the cart drawer takes one line back out.
export default {
  steps: [
    { type: ["Search products input", "Acacia Serving Board"] },
    { click: "Acacia Serving Board product link" },
    { click: "Walnut colour swatch" },
    { click: "Size Large button" },
    { click: "Add to cart button" },
    { click: "Close cart button" },
    { click: "Back to all products link" },
    { type: ["Search products input", "Teak Utensil Set"] },
    { click: "Teak Utensil Set product link" },
    { click: "Add to cart button" },
    { click: "Remove Teak Utensil Set from cart button" },
  ],
};