// Queue Paper Boats through the row menu, then play Violet Hour from a new
// search.
export default {
  steps: [
    { click: "Search" },
    { type: ["Search input", "Paper Boats"] },
    { hover: "More options for Paper Boats by Mira Vale" },
    { click: "More options for Paper Boats by Mira Vale" },
    { click: "Add Paper Boats by Mira Vale to queue" },
    { type: ["Search input", "Violet Hour"] },
    { hover: "Play Violet Hour by Mira Vale" },
    { click: "Play Violet Hour by Mira Vale" },
  ],
};