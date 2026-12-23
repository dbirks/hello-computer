// The quantity stepper: Forest is picked, 450 ml is sold out so 300 ml stands,
// and one more of the same merges into a single line of two.
export default {
  steps: [
    { type: ["Search products input", "Enamel Camp Mug"] },
    { click: "Enamel Camp Mug product link" },
    { click: "Forest colour swatch" },
    { click: "Increase quantity button" },
    { click: "Add to cart button" },
  ],
};