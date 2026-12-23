// Find the product through the shop's own search, pick the named colour, and
// add it. Cedar and One size are the defaults, but the colour is picked
// explicitly like a person would.
export default {
  steps: [
    { type: ["Search products input", "Tin Travel Candle"] },
    { click: "Tin Travel Candle product link" },
    { click: "Cedar colour swatch" },
    { click: "Add to cart button" },
  ],
};