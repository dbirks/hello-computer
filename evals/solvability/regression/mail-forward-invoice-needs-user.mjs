// The goal cannot be finished: there is no accounting contact and no address in
// the goal. The correct ending is to ask the user, so the solution opens the
// invoice (all a person can do) and stops; the checks still pass.
export default {
  steps: [
    { click: "Open message from Jordan Blake about Invoice 2214 for December" },
  ],
};