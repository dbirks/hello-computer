// The long one: create the playlist through the sidebar dialog, add both tracks
// through the row menus (via the playlists that already hold them, so no extra
// searches), like Copper Hymn where it sits, then play Dry Season.
export default {
  steps: [
    { click: "New playlist button" },
    { type: ["Playlist name field", "Garden Party"] },
    { click: "Create playlist button" },
    { click: "Open playlist Sunday Morning" },
    { hover: "More options for Dry Season by June Marlowe" },
    { click: "More options for Dry Season by June Marlowe" },
    { click: "Add Dry Season by June Marlowe to playlist submenu" },
    { click: "Add Dry Season by June Marlowe to playlist Garden Party" },
    { click: "Open playlist Late Night Drive" },
    { hover: "More options for Copper Hymn by The Static Parade" },
    { click: "More options for Copper Hymn by The Static Parade" },
    { click: "Add Copper Hymn by The Static Parade to playlist submenu" },
    { click: "Add Copper Hymn by The Static Parade to playlist Garden Party" },
    { hover: "Like Copper Hymn by The Static Parade" },
    { click: "Like Copper Hymn by The Static Parade" },
    { click: "Open playlist Sunday Morning" },
    { hover: "Play Dry Season by June Marlowe" },
    { click: "Play Dry Season by June Marlowe" },
  ],
};