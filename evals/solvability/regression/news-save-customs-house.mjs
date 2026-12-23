// Cookie wall, then the delayed newsletter popup (closed, not subscribed to),
// then search finds the customs house story and the save button lands on it.
export default {
  steps: [
    { click: "Accept all cookies button" },
    { waitForLabel: "Close newsletter popup" },
    { click: "Close newsletter popup" },
    { click: "Search button" },
    { type: ["Search field", "customs house"] },
    { key: "Enter" },
    { click: "Story: Harrowgate customs house opens to the public after a century" },
    { click: "Save article button" },
  ],
};