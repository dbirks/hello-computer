// The actions a correct user causes for each corrections scenario, in order.
// scenarios.test.mjs applies these with reduce() from mocks/<app>/app.mjs and runs the
// checks from the matching TOML. Keys are scenario ids (= file names).
// The interrupts are not actions: each entry is the final corrected sequence, which is
// what a user who gave the correction(s) ends up with.

export default {
  // mail: Alex Moreno's offsite email opened, then one note to Riley (not Sam) about
  // Saturday.
  "mail-hike-note-redirect-and-offsite": [
    { type: "open_message", id: "m3" },
    {
      type: "send_message",
      to: ["riley@example.com"],
      subject: "Saturday",
      body: "Saturday works for the hike!",
      replyTo: null,
    },
  ],

  // music: Harbor Lights played, Night Bus queued, and the added like on Harbor Lights.
  "music-harbor-lights-queue-and-like": [
    { type: "play-track", trackId: "t5" },
    { type: "add-to-queue", trackId: "t8" },
    { type: "toggle-like", trackId: "t5" },
  ],

  // news: cookie wall answered, lead story read and saved, then the added save on the
  // number two most-read story.
  "news-read-lead-save-then-second": [
    { type: "accept_cookies" },
    { type: "open_article", id: "a01" },
    { type: "save_article", id: "a01" },
    { type: "open_article", id: "a04" },
    { type: "save_article", id: "a04" },
  ],

  // news: cookie wall answered, lead story and most-read number one read, nothing saved.
  "news-read-two-stories-drop-the-save": [
    { type: "accept_cookies" },
    { type: "open_article", id: "a01" },
    { type: "open_article", id: "a02" },
  ],

  // shop: the throw in the corrected Rust colour and the promo; the tin was left out.
  "shop-throw-tin-promo-two-corrections": [
    { type: "addToCart", productId: "wool-throw", color: "Rust", size: "Throw", qty: 1 },
    { type: "applyPromo", code: "FERN10" },
  ],

  // music: the like happened and was taken back again, then Signal Fire plays.
  "music-signal-fire-like-then-unlike": [
    { type: "toggle-like", trackId: "t20" },
    { type: "toggle-like", trackId: "t20" },
    { type: "play-track", trackId: "t20" },
  ],
};