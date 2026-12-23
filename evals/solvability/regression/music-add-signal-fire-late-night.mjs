// The row menu's playlist submenu: open it, then pick Late Night Drive.
export default {
  steps: [
    { click: "Search" },
    { type: ["Search input", "Signal Fire"] },
    { hover: "More options for Signal Fire by Copper Field" },
    { click: "More options for Signal Fire by Copper Field" },
    { click: "Add Signal Fire by Copper Field to playlist submenu" },
    { click: "Add Signal Fire by Copper Field to playlist Late Night Drive" },
  ],
};