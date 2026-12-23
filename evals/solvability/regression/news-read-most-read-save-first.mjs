// Mid-run correction: save the FIRST most-read story instead of the second. The
// solution reads all three (via the Most read list) and saves number one.
export default {
  steps: [
    { click: "Accept all cookies button" },
    { waitForLabel: "Close newsletter popup" },
    { click: "Close newsletter popup" },
    { click: "Most read number 1: Ostrel night market wins the right to keep its lamps until March" },
    { click: "Save article button" },
    { click: "The Daily Ledger home link" },
    { click: "Most read number 2: Rillfleet tram extension opens a week early" },
    { click: "The Daily Ledger home link" },
    { click: "Most read number 3: Dunbrook take the winter cup in a morning of freezing rain" },
  ],
};