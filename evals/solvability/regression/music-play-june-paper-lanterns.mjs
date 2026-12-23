// Two tracks share the title; the label carries the artist, so the June Marlowe
// row is the one hovered and played.
export default {
  steps: [
    { click: "Search" },
    { type: ["Search input", "Paper Lanterns"] },
    { hover: "Play Paper Lanterns by June Marlowe" },
    { click: "Play Paper Lanterns by June Marlowe" },
  ],
};