// The full checkout: product choices, the cart drawer, the validated form with
// its scrollable state dropdown, standard delivery (the default), and the
// review dialog.
export default {
  steps: [
    { type: ["Search products input", "Beeswax Pillar Candle"] },
    { click: "Beeswax Pillar Candle product link" },
    { click: "Honey colour swatch" },
    { click: "Size Medium button" },
    { click: "Add to cart button" },
    { click: "Checkout button" },
    { type: ["Email field", "dana@example.com"] },
    { type: ["Full name field", "Dana Fox"] },
    { type: ["Address field", "12 River Street"] },
    { type: ["City field", "Springfield"] },
    { click: "State dropdown" },
    { click: "State option: Illinois" },
    { type: ["ZIP code field", "62704"] },
    { click: "Place order button" },
    { click: "Confirm place order button" },
  ],
};