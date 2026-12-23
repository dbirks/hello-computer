// Hover the row so the hover-only play button appears, then play it.
export default {
  steps: [
    { click: "Search" },
    { type: ["Search input", "Velvet Static"] },
    { hover: "Play Velvet Static by Glass Coyote" },
    { click: "Play Velvet Static by Glass Coyote" },
  ],
};