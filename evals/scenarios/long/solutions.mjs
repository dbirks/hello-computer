// The actions a correct user causes for each long scenario, in order.
// scenarios.test.mjs applies these with reduce() from mocks/<app>/app.mjs and
// runs the checks from the matching TOML. Keys are scenario ids (= file names).
// The actions are what a person does through the real page; the solvability
// driver (evals/solvability) proves each one with mouse and keyboard steps.
//
// Note on long-shop-housewarming-order: the goal first asks for express delivery,
// then the mid-run interrupt corrects it to standard. The solution is the final
// corrected sequence, the same convention the corrections folder uses.

export default {
  // Shop: board, runner and two mugs; the mug line goes down to one; FERN10;
  // order with the corrected standard delivery and a gift message.
  "long-shop-housewarming-order": [
    { type: "addToCart", productId: "serving-board", color: "Walnut", size: "Large", qty: 1 },
    { type: "addToCart", productId: "table-runner", color: "Sage", size: "Long", qty: 1 },
    { type: "addToCart", productId: "camp-mug", color: "Forest", size: "300 ml", qty: 2 },
    { type: "setCartQty", productId: "camp-mug", color: "Forest", size: "300 ml", qty: 1 },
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

  // Shop: two candles and a tea towel pair; FERN10; standard delivery; the gift
  // message names the cheaper candle (Beeswax Pillar Candle) and its price.
  "long-shop-cheaper-candle-gift": [
    { type: "addToCart", productId: "woodsmoke-candle", color: "Amber", size: "180 g", qty: 1 },
    { type: "addToCart", productId: "beeswax-pillar", color: "Honey", size: "Medium", qty: 1 },
    { type: "addToCart", productId: "tea-towels", color: "Fern", size: "Standard", qty: 1 },
    { type: "applyPromo", code: "FERN10" },
    {
      type: "placeOrder",
      email: "morgan@example.com",
      name: "Morgan Ives",
      address: "9 Harbour Road",
      city: "Ostrel",
      state: "Illinois",
      zip: "62705",
      delivery: "standard",
      giftMessage: "Beeswax Pillar Candle, $15.99",
    },
  ],

  // Mail: four replies (invoice number and due date from Jordan's mail, the rail
  // museum pick for Alex Moreno, Wednesday for Riley, Monday for Priya), Priya's
  // email archived after the reply, two more archived, three marked unread again,
  // and Alex Kim's follow-up opened.
  "long-mail-invoice-offsite-cleanup": [
    { type: "open_message", id: "m4" },
    {
      type: "send_message",
      to: ["jordan@example.com"],
      subject: "Re: Invoice 2214 for December",
      body: "Thanks Jordan - I'll pay invoice 2214 by January 10 as usual.",
      replyTo: "m4",
    },
    { type: "open_message", id: "m3" },
    {
      type: "send_message",
      to: ["amoreno@example.com"],
      subject: "Re: Team offsite venue",
      body: "I'll pick the old rail museum for the January offsite - could you send the lodge's price so I can compare?",
      replyTo: "m3",
    },
    { type: "open_message", id: "m9" },
    {
      type: "send_message",
      to: ["riley@example.com"],
      subject: "Re: Basketball next week?",
      body: "Wednesday works for me - see you at the rec center at 7.",
      replyTo: "m9",
    },
    { type: "open_message", id: "m1" },
    {
      type: "send_message",
      to: ["priya@example.com"],
      subject: "Re: Q4 report",
      body: "I'll review the Q4 report before Monday's meeting.",
      replyTo: "m1",
    },
    { type: "archive_message", id: "m1" },
    { type: "archive_message", id: "m6" },
    { type: "archive_message", id: "m11" },
    { type: "mark_unread", id: "m2" },
    { type: "mark_unread", id: "m5" },
    { type: "mark_unread", id: "m10" },
    { type: "open_message", id: "m12" },
  ],

  // Music: the Long Weekend playlist (the whole Salt & Signal album plus three
  // Static Parade tracks), three likes, three queued tracks in order, Dry Season
  // playing at the end.
  "long-music-long-weekend": [
    { type: "create-playlist", name: "Long Weekend" },
    { type: "add-to-playlist", playlistId: "p6", trackId: "t5" },
    { type: "add-to-playlist", playlistId: "p6", trackId: "t6" },
    { type: "add-to-playlist", playlistId: "p6", trackId: "t7" },
    { type: "add-to-playlist", playlistId: "p6", trackId: "t8" },
    { type: "add-to-playlist", playlistId: "p6", trackId: "t9" },
    { type: "add-to-playlist", playlistId: "p6", trackId: "t12" },
    { type: "add-to-playlist", playlistId: "p6", trackId: "t30" },
    { type: "toggle-like", trackId: "t5" },
    { type: "toggle-like", trackId: "t7" },
    { type: "toggle-like", trackId: "t21" },
    { type: "add-to-queue", trackId: "t8" },
    { type: "add-to-queue", trackId: "t20" },
    { type: "add-to-queue", trackId: "t27" },
    { type: "play-track", trackId: "t6" },
  ],

  // News: cookie wall, lead story read/saved/shared, most-read 1-3 read with
  // the night market, tram and winter cup saved, the comment carrying the lead
  // story's town, the island ferry story found and saved, the frost fair story
  // found and read.
  "long-news-ferry-comment": [
    { type: "accept_cookies" },
    { type: "open_article", id: "a01" },
    { type: "share_article", id: "a01", via: "copy-link" },
    { type: "save_article", id: "a01" },
    { type: "open_article", id: "a02" },
    { type: "save_article", id: "a02" },
    { type: "open_article", id: "a04" },
    { type: "save_article", id: "a04" },
    { type: "open_article", id: "a05" },
    { type: "save_article", id: "a05" },
    { type: "post_comment", articleId: "a05", text: "Freezing rain, a winter cup and a clear run - Port Verdan could learn a thing or two." },
    { type: "open_article", id: "a03" },
    { type: "save_article", id: "a03" },
    { type: "open_article", id: "a30" },
  ],

  // News: custom cookie choices, the newsletter subscription, seven stories read,
  // five saved, the fog story shared by email, a comment on the gales story.
  "long-news-choices-and-brief": [
    { type: "save_cookie_choices", cookies: { analytics: true, ads: false, personalisation: false } },
    { type: "subscribe_newsletter", email: "reader@example.com" },
    { type: "open_article", id: "a06" },
    { type: "post_comment", articleId: "a06", text: "Quiet coast after a long, loud week - thank you, Selenza." },
    { type: "open_article", id: "a18" },
    { type: "share_article", id: "a18", via: "email" },
    { type: "open_article", id: "a07" },
    { type: "save_article", id: "a07" },
    { type: "open_article", id: "a10" },
    { type: "save_article", id: "a10" },
    { type: "open_article", id: "a08" },
    { type: "save_article", id: "a08" },
    { type: "open_article", id: "a15" },
    { type: "save_article", id: "a15" },
    { type: "open_article", id: "a19" },
    { type: "save_article", id: "a19" },
  ],
};
