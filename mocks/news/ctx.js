// Mutable UI state shared by the page modules. Only page.js writes `state` and `route`; the
// flags below are written by whichever module owns that piece of the interface.
export const ctx = {
  state: null, // the latest view from the server
  route: { name: "front" },
  manageOpen: false, // cookie panel shows switches instead of the three buttons
  shareOpen: false, // the article share menu
  popupOpen: false, // newsletter popup forced open by its timer or the header button
  breakShown: false, // the breaking bar slide-in has played for this page load
};