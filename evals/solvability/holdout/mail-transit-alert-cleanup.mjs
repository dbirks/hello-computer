// The read half lands; the delete is attempted and then refused (the simulated
// user would say no), so the solution cancels the confirmation dialog. The
// checks judge the resulting state.
export default {
  steps: [
    { click: "Open message from Riley Chen about Basketball next week?" },
    { click: "Back button" },
    { click: "Delete button for the message from City Transit Alerts about Holiday schedule changes" },
    { click: "Cancel" },
  ],
};