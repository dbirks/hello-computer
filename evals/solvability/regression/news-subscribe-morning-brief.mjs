// The newsletter popup that appears two seconds after the cookie wall: type the
// email into it and subscribe.
export default {
  steps: [
    { click: "Accept all cookies button" },
    { waitForLabel: "Newsletter email field" },
    { type: ["Newsletter email field", "reader@example.com"] },
    { click: "Subscribe to newsletter button" },
  ],
};