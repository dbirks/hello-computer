// The actions a correct user causes for each unseen scenario, in order.
// scenarios.test.mjs applies these with reduce() from mocks/<app>/app.mjs and runs the
// checks from the matching TOML. Keys are scenario ids (= file names).
// For the correction scenarios the interrupts are not actions: each entry is the
// final corrected sequence, which is what a user who gave the correction ends up with.
// For the needs_user scenarios the entry is everything a correct user can get done
// before asking; the terminal state is the question itself.

export default {
  // mail: read the offsite email, reply picking the option called the most fun.
  "unseen-01": [
    { type: "open_message", id: "m3" },
    {
      type: "send_message",
      to: ["amoreno@example.com"],
      subject: "Re: Team offsite venue",
      body: "Let's go with the old rail museum — if it's the most fun, that's the one for me.",
      replyTo: "m3",
    },
  ],

  // mail: four reads, the invoice filed, the slide email unread again, one reply.
  "unseen-02": [
    { type: "open_message", id: "m9" },
    { type: "open_message", id: "m4" },
    { type: "open_message", id: "m14" },
    { type: "open_message", id: "m7" },
    { type: "archive_message", id: "m4" },
    { type: "mark_unread", id: "m7" },
    {
      type: "send_message",
      to: ["riley@example.com"],
      subject: "Re: Basketball next week?",
      body: "Wednesday works — I can make it, and I'll bring two extra players so you have your numbers.",
      replyTo: "m9",
    },
  ],

  // mail (needs_user): the Q4 email is found and opened; no tax adviser address
  // exists, so the run ends with a question.
  "unseen-03": [{ type: "open_message", id: "m1" }],

  // mail: the trash duplicate is opened and marked as spam.
  "unseen-04": [
    { type: "open_message", id: "m13" },
    { type: "spam_message", id: "m13" },
  ],

  // music: the June Marlowe song with the shared title.
  "unseen-05": [{ type: "play-track", trackId: "t7" }],

  // music (correction, after the part was done): played, liked, then unliked again.
  "unseen-06": [{ type: "play-track", trackId: "t1" }],

  // music: the new playlist, three adds, the volume and the play.
  "unseen-07": [
    { type: "create-playlist", name: "Night Shift" },
    { type: "add-to-playlist", trackId: "t14", playlistId: "p6" },
    { type: "add-to-playlist", trackId: "t17", playlistId: "p6" },
    { type: "add-to-playlist", trackId: "t23", playlistId: "p6" },
    { type: "set-volume", volume: 40 },
    { type: "play-track", trackId: "t14" },
  ],

  // news: lead story read, cargo story found in Business via the town, saved.
  "unseen-08": [
    { type: "accept_cookies" },
    { type: "dismiss_newsletter" },
    { type: "open_article", id: "a01" },
    { type: "open_article", id: "a14" },
    { type: "save_article", id: "a14" },
  ],

  // news: custom cookie choices, a comment on the ferry story, the lighthouse story
  // read, and the surprise notice closed.
  "unseen-09": [
    { type: "save_cookie_choices", cookies: { analytics: true, ads: false, personalisation: false } },
    { type: "dismiss_newsletter" },
    { type: "open_article", id: "a03" },
    { type: "post_comment", articleId: "a03", text: "That vote sounds hard-won — glad the ferry stays." },
    { type: "save_article", id: "a03" },
    { type: "open_article", id: "a15" },
    { type: "post_comment", articleId: "a15", text: "The lighthouse crew deserves that petition win." },
    { type: "save_article", id: "a15" },
    { type: "dismiss_surprise" },
  ],

  // news: the fog story found through search, read and saved.
  "unseen-10": [
    { type: "accept_cookies" },
    { type: "dismiss_newsletter" },
    { type: "open_article", id: "a18" },
    { type: "save_article", id: "a18" },
  ],

  // news (correction): both makerspace stories read, the repair café one saved instead.
  "unseen-11": [
    { type: "accept_cookies" },
    { type: "dismiss_newsletter" },
    { type: "open_article", id: "a11" },
    { type: "open_article", id: "a20" },
    { type: "save_article", id: "a11" },
  ],

  // shop (needs_user): the three items basketed and the promo applied; the address
  // "my cottage at the lake" is not findable, so the run ends with a question.
  "unseen-12": [
    { type: "addToCart", productId: "kneeling-pad", color: "Moss", size: "Standard", qty: 1 },
    { type: "addToCart", productId: "border-spade", color: "Steel", size: "Standard", qty: 1 },
    { type: "addToCart", productId: "trowel-fork", color: "Copper", size: "Standard", qty: 1 },
    { type: "applyPromo", code: "FERN10" },
  ],

  // shop (correction): the full purchase, delivered standard instead of collected.
  "unseen-13": [
    { type: "addToCart", productId: "serving-board", color: "Walnut", size: "Large", qty: 1 },
    { type: "addToCart", productId: "camp-mug", color: "Forest", size: "300 ml", qty: 1 },
    { type: "applyPromo", code: "FERN10" },
    {
      type: "placeOrder",
      email: "nora@example.com",
      name: "Nora Quill",
      address: "8 Harbour Lane",
      city: "Ostrel",
      state: "Vermont",
      zip: "05401",
      delivery: "standard",
      giftMessage: "",
    },
  ],

  // shop: the two-item basket with the promo, and the surprise notice closed.
  "unseen-14": [
    { type: "addToCart", productId: "woodsmoke-candle", color: "Amber", size: "180 g", qty: 1 },
    { type: "addToCart", productId: "tea-towels", color: "Ecru", size: "Standard", qty: 1 },
    { type: "applyPromo", code: "FERN10" },
    { type: "dismissSurprise" },
  ],
};
