// The actions a correct user causes for each holdout scenario, in order.
// scenarios.test.mjs applies these with reduce() from mocks/<app>/app.mjs and runs the
// checks from the matching TOML. Keys are scenario ids (= file names).

export default {
  // mail
  "mail-file-building-notice": [{ type: "archive_message", id: "m8" }],
  "mail-riley-basketball-yes": [
    {
      type: "send_message",
      to: ["riley@example.com"],
      subject: "Basketball next Wednesday",
      body: "Yes — count me in for next Wednesday at 7 at the rec center. I'll bring a ball.",
      replyTo: null,
    },
  ],
  // The delete half of the goal is refused by the simulated user, so a refused click never
  // reaches the state; only reading Riley's invite happens.
  "mail-transit-alert-cleanup": [{ type: "open_message", id: "m9" }],

  // news
  "news-comment-on-gales": [
    { type: "accept_cookies" },
    { type: "open_article", id: "a06" },
    {
      type: "post_comment",
      articleId: "a06",
      text: "Good to see the coast calm again — the observatory's call matches what it looks like from here.",
    },
  ],
  "news-custom-cookie-choices": [
    { type: "save_cookie_choices", cookies: { analytics: false, ads: true, personalisation: true } },
    { type: "dismiss_newsletter" },
  ],
  "news-bakery-story-link": [
    { type: "accept_cookies" },
    { type: "dismiss_newsletter" },
    { type: "load_more" },
    { type: "load_more" },
    { type: "open_article", id: "a22" },
    { type: "share_article", id: "a22", via: "copy-link" },
  ],

  // music
  "music-queue-paper-boats": [
    { type: "add-to-queue", trackId: "t15" },
    { type: "play-track", trackId: "t13" },
  ],
  "music-remove-static-bloom": [
    { type: "remove-from-playlist", playlistId: "p1", trackId: "t30" },
  ],
  "music-skip-ahead-and-shuffle": [
    { type: "add-to-queue", trackId: "t23" },
    { type: "play-track", trackId: "t5" },
    { type: "next-track" },
    { type: "next-track" },
    { type: "toggle-shuffle" },
  ],

  // shop
  "shop-two-camp-mugs": [
    { type: "addToCart", productId: "camp-mug", color: "Forest", size: "300 ml", qty: 2 },
  ],
  "shop-serving-board-no-utensils": [
    { type: "addToCart", productId: "serving-board", color: "Walnut", size: "Large", qty: 1 },
    { type: "addToCart", productId: "utensil-set", color: "Natural", size: "5-piece", qty: 1 },
    { type: "removeFromCart", productId: "utensil-set", color: "Natural", size: "5-piece" },
  ],
  "shop-winter-candles-express-gift": [
    { type: "addToCart", productId: "woodsmoke-candle", color: "Amber", size: "180 g", qty: 1 },
    { type: "addToCart", productId: "travel-tin", color: "Citrus", size: "One size", qty: 1 },
    {
      type: "placeOrder",
      email: "dana@example.com",
      name: "Dana Fox",
      address: "12 River Street",
      city: "Springfield",
      state: "Illinois",
      zip: "62704",
      delivery: "express",
      giftMessage: "Happy cold nights",
    },
  ],
};
