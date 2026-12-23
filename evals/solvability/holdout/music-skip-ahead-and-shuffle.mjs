// Play Harbor Lights, skip ahead twice with the player's Next button, add Salt
// Water to the queue through the row menu, and switch shuffle on.
export default {
  steps: [
    { click: "Search" },
    { type: ["Search input", "Harbor Lights"] },
    { hover: "Play Harbor Lights by June Marlowe" },
    { click: "Play Harbor Lights by June Marlowe" },
    { click: "Next button" },
    { click: "Next button" },
    { type: ["Search input", "Salt Water"] },
    { hover: "More options for Salt Water by Low Beacon" },
    { click: "More options for Salt Water by Low Beacon" },
    { click: "Add Salt Water by Low Beacon to queue" },
    { click: "Shuffle button" },
  ],
};