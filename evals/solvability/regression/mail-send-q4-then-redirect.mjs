// Mid-run correction: the recipient becomes Alex Moreno. The solution simply
// does what the corrected goal asks: a fresh message to Alex Moreno picked from
// the autocomplete, about the Q4 report.
export default {
  steps: [
    { click: "Compose button" },
    { type: ["To field", "Moreno"] },
    { click: "Contact Alex Moreno" },
    { type: ["Subject field", "Q4 report is ready"] },
    { type: ["Body field", "The Q4 report is ready for review."] },
    { click: "Send button" },
  ],
};