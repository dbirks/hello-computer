// A fresh message from scratch: the recipient comes from the autocomplete, and
// the body carries the yes.
export default {
  steps: [
    { click: "Compose button" },
    { type: ["To field", "Riley"] },
    { click: "Contact Riley Chen" },
    { type: ["Subject field", "Basketball next Wednesday"] },
    { type: ["Body field", "Yes - count me in for Wednesday 7 PM at the rec center."] },
    { click: "Send button" },
  ],
};