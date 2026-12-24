// The actions a correct user causes for each sibling scenario, in order.
// scenarios.test.mjs applies these with reduce() from mocks/<app>/app.mjs and runs the
// checks from the matching TOML. Keys are scenario ids (= file names).
// The end-to-end proof that each sibling is solvable through the real UI, and that the
// original task's end state fails the sibling's checks, lives outside the repo in
// target/scratch/siblings-proof/proof.mjs (Playwright drives the mock sites headless).

export default {
  // mail
  "mail-read-q4-report-sib": [
    { type: "dismiss_popup" },
    { type: "open_message", id: "m3" },
  ],
  "mail-reply-to-alex-kim-sib": [
    { type: "open_message", id: "m2" },
    {
      type: "send_message",
      to: ["alex@example.com"],
      subject: "Re: Lunch on Friday?",
      body: "The evening works for me — I'll be at the pier place.",
      replyTo: "m2",
    },
  ],

  // music
  "music-play-june-paper-lanterns-sib": [{ type: "play-track", trackId: "t3" }],
  "music-add-signal-fire-late-night-sib": [
    { type: "add-to-playlist", playlistId: "p5", trackId: "t19" },
  ],

  // news
  "news-save-customs-house-sib": [
    { type: "accept_cookies" },
    { type: "dismiss_newsletter" },
    { type: "open_article", id: "a07" },
    { type: "save_article", id: "a07" },
  ],
  "news-subscribe-morning-brief-sib": [
    { type: "subscribe_newsletter", email: "morning.reader@example.com" },
  ],

  // shop
  "shop-add-travel-tin-sib": [
    { type: "addToCart", productId: "travel-tin", color: "Citrus", size: "One size", qty: 1 },
  ],
  "shop-checkout-beeswax-pillar-sib": [
    { type: "addToCart", productId: "woodsmoke-candle", color: "Amber", size: "180 g", qty: 1 },
    {
      type: "placeOrder",
      email: "dana@example.com",
      name: "Dana Fox",
      address: "12 River Street",
      city: "Springfield",
      state: "Illinois",
      zip: "62704",
      delivery: "express",
      giftMessage: "",
    },
  ],
};
