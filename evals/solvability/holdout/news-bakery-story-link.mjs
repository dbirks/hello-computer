// Mid-run correction: don't save the story — copy its link instead. The
// solution reads it and copies the link from the share menu.
export default {
  steps: [
    { click: "Accept all cookies button" },
    { waitForLabel: "Close newsletter popup" },
    { click: "Close newsletter popup" },
    { click: "Search button" },
    { type: ["Search field", "dockside bakery"] },
    { key: "Enter" },
    { click: "Story: Dockside bakery stays open late after a staff vote and a small loan" },
    { click: "Share article button" },
    { click: "Copy link menu item" },
  ],
};