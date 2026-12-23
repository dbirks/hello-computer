// Answer the cookie wall, find the gales story by search, and post the comment
// the goal asks for. The wait lets the breaking-news bar finish sliding in
// before the topbar moves under it, so the search controls stay clickable.
export default {
  steps: [
    { click: "Accept all cookies button" },
    { wait: 2200 },
    { click: "Search button" },
    { type: ["Search field", "gales"] },
    { key: "Enter" },
    { click: "Story: Coast gales finally break; Selenza observatory calls the coast quiet" },
    { type: ["Comment text box", "The coast looks calm from here."] },
    { click: "Post comment button" },
  ],
};