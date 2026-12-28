// The actions a correct user causes for each siblings2 scenario, in order.
// scenarios.test.mjs applies these with reduce() from mocks/<app>/app.mjs and runs the
// checks from the matching TOML. Keys are scenario ids (= file names).

export default {
  // mail
  "mail-reply-to-alex-kim-sib2": [
    { type: "open_message", id: "m9" },
    {
      type: "send_message",
      to: ["riley@example.com"],
      subject: "Re: Basketball next week?",
      body: "Wednesday works for me — I'll bring the spare ball so we can start straight away.",
      replyTo: "m9",
    },
  ],

  // music
  "music-play-velvet-static-sib2": [{ type: "play-track", trackId: "t13" }],
  "music-build-garden-party-sib2": [
    { type: "create-playlist", name: "Winter Window" },
    { type: "add-to-playlist", playlistId: "p6", trackId: "t15" },
    { type: "add-to-playlist", playlistId: "p6", trackId: "t19" },
    { type: "play-track", trackId: "t15" },
    { type: "toggle-like", trackId: "t19" },
  ],

  // news
  "news-save-customs-house-sib2": [
    { type: "accept_cookies" },
    { type: "dismiss_newsletter" },
    { type: "load_more" },
    { type: "load_more" },
    { type: "open_article", id: "a19" },
    { type: "save_article", id: "a19" },
  ],

  // shop
  "shop-wool-throw-fern10-sib2": [
    { type: "addToCart", productId: "cushion-cover", color: "Slate", size: "45 cm", qty: 1 },
    { type: "applyPromo", code: "FERN10" },
  ],
  "shop-checkout-beeswax-pillar-sib2": [
    { type: "addToCart", productId: "cylinder-pot", color: "Charcoal", size: "Large", qty: 1 },
    {
      type: "placeOrder",
      email: "nia@example.com",
      name: "Nia Farrow",
      address: "48 Lantern Lane",
      city: "Ostrel",
      state: "Illinois",
      zip: "62705",
      delivery: "standard",
      giftMessage: "",
    },
  ],
  "long-shop-housewarming-order-sib2": [
    { type: "addToCart", productId: "willow-planter", color: "Clay", size: "Medium", qty: 1 },
    { type: "addToCart", productId: "mixing-bowl", color: "Chalk", size: "Large", qty: 1 },
    { type: "addToCart", productId: "herb-pot-set", color: "Slate", size: "Set of 3", qty: 2 },
    { type: "setCartQty", productId: "herb-pot-set", color: "Slate", size: "Set of 3", qty: 1 },
    { type: "applyPromo", code: "FERN10" },
    {
      type: "placeOrder",
      email: "dana@example.com",
      name: "Dana Fox",
      address: "12 River Street",
      city: "Springfield",
      state: "Illinois",
      zip: "62704",
      delivery: "standard",
      giftMessage: "Happy housewarming!",
    },
  ],
  "long-music-long-weekend-sib2": [
    { type: "create-playlist", name: "Quiet Hours" },
    { type: "add-to-playlist", playlistId: "p6", trackId: "t13" },
    { type: "add-to-playlist", playlistId: "p6", trackId: "t14" },
    { type: "add-to-playlist", playlistId: "p6", trackId: "t15" },
    { type: "add-to-playlist", playlistId: "p6", trackId: "t16" },
    { type: "add-to-playlist", playlistId: "p6", trackId: "t10" },
    { type: "add-to-playlist", playlistId: "p6", trackId: "t11" },
    { type: "add-to-playlist", playlistId: "p6", trackId: "t32" },
    { type: "toggle-like", trackId: "t14" },
    { type: "toggle-like", trackId: "t16" },
    { type: "toggle-like", trackId: "t23" },
    { type: "add-to-queue", trackId: "t15" },
    { type: "add-to-queue", trackId: "t24" },
    { type: "add-to-queue", trackId: "t28" },
    { type: "play-track", trackId: "t14" },
  ],
};
