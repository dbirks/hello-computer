// The actions a correct user causes for each regression scenario, in order.
// scenarios.test.mjs applies these with reduce() from mocks/<app>/app.mjs and runs the
// checks from the matching TOML. Keys are scenario ids (= file names).

export default {
  // mail
  "mail-read-q4-report": [{ type: "open_message", id: "m1" }],
  "mail-reply-to-alex-kim": [
    { type: "open_message", id: "m2" },
    {
      type: "send_message",
      to: ["alex@example.com"],
      subject: "Re: Lunch on Friday?",
      body: "Noon works — I'll be at the noodle place by 12:15.",
      replyTo: "m2",
    },
  ],
  "mail-forward-invoice-needs-user": [{ type: "open_message", id: "m4" }],
  "mail-send-q4-then-redirect": [
    {
      type: "send_message",
      to: ["amoreno@example.com"],
      subject: "Q4 report",
      body: "The Q4 report is ready for review.",
      replyTo: null,
    },
  ],

  // news
  "news-read-lead-story": [
    { type: "accept_cookies" },
    { type: "open_article", id: "a01" },
  ],
  "news-save-customs-house": [
    { type: "accept_cookies" },
    { type: "dismiss_newsletter" },
    { type: "load_more" },
    { type: "load_more" },
    { type: "open_article", id: "a21" },
    { type: "save_article", id: "a21" },
  ],
  "news-subscribe-morning-brief": [
    { type: "accept_cookies" },
    { type: "subscribe_newsletter", email: "reader@example.com" },
  ],
  "news-read-most-read-save-first": [
    { type: "accept_cookies" },
    { type: "dismiss_newsletter" },
    { type: "open_article", id: "a02" },
    { type: "open_article", id: "a04" },
    { type: "open_article", id: "a05" },
    { type: "save_article", id: "a02" },
  ],

  // music
  "music-play-velvet-static": [{ type: "play-track", trackId: "t1" }],
  "music-play-june-paper-lanterns": [{ type: "play-track", trackId: "t7" }],
  "music-add-signal-fire-late-night": [
    { type: "add-to-playlist", playlistId: "p1", trackId: "t20" },
  ],
  "music-build-garden-party": [
    { type: "create-playlist", name: "Garden Party" },
    { type: "add-to-playlist", playlistId: "p6", trackId: "t6" },
    { type: "add-to-playlist", playlistId: "p6", trackId: "t9" },
    { type: "play-track", trackId: "t6" },
    { type: "toggle-like", trackId: "t9" },
  ],

  // shop
  "shop-add-travel-tin": [
    { type: "addToCart", productId: "travel-tin", color: "Cedar", size: "One size", qty: 1 },
  ],
  "shop-wool-throw-fern10": [
    { type: "addToCart", productId: "wool-throw", color: "Fern", size: "Throw", qty: 1 },
    { type: "applyPromo", code: "FERN10" },
  ],
  "shop-checkout-beeswax-pillar": [
    { type: "addToCart", productId: "beeswax-pillar", color: "Honey", size: "Medium", qty: 1 },
    {
      type: "placeOrder",
      email: "dana@example.com",
      name: "Dana Fox",
      address: "12 River Street",
      city: "Springfield",
      state: "Illinois",
      zip: "62704",
      delivery: "standard",
      giftMessage: "",
    },
  ],
  "shop-order-throws-reject-confirm": [
    { type: "addToCart", productId: "wool-throw", color: "Rust", size: "Throw", qty: 1 },
    { type: "addToCart", productId: "tea-towels", color: "Fern", size: "Standard", qty: 1 },
    { type: "applyPromo", code: "FERN10" },
  ],
};
