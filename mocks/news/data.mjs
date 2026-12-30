// Invented content for The Daily Ledger. Every place, person, company and event here is
// fictional. Dates are fixed strings so the mock is fully deterministic.

function makeParagraphs(seed, index) {
  const { place, person, role, topic, detail } = seed;
  const variants = [
    () => [
      `${place} — ${detail}. The decision caps weeks of negotiation and is being watched well beyond the district.`,
      `${person}, ${role}, called the outcome "long overdue" and promised the next steps within the week. "People here want certainty more than anything," they said.`,
      `The plan reshapes ${topic} for the whole district. Early estimates put the first phase at just under four months, with public meetings planned for three neighbourhoods.`,
      `Not everyone is convinced. A group of shopkeepers has started a petition asking for a slower timeline, while several families said they were relieved but wary of delays.`,
      `Figures released this week show that interest has grown steadily since spring, and two neighbouring towns have asked for the same programme to be extended to them.`,
      `Independent observers have been invited to review the first phase of the work. Their findings are due before the end of the quarter and will be published in full.`,
      `The next public update is expected in early January. Until then, the hotline staffed since March stays open, and questions can be put in person at the ${place} office.`,
    ],
    () => [
      `${detail} — that is the short version of what has been unfolding in ${place} for the better part of a year.`,
      `${person}, ${role}, has been at the centre of it from the start. "We knew this day would come," they said. "What we did not expect was how quickly the paperwork would clear."`,
      `For ${topic}, the change is practical rather than symbolic. Schedules, funding and staffing all shift with it, and the first revised timetables are already being printed.`,
      `Critics say the transition has been handled quietly. "Nobody warned us," said one resident, who asked that their objection be read aloud at the next meeting instead of attributed.`,
      `Support has been louder. Markets, transport operators and two rival groups have all issued statements of welcome, and the community hall is booked out for the week.`,
      `The wider picture is still forming. Two other districts have asked for briefings, and a summary of the programme is due out next month.`,
      `For now, life in ${place} goes on around the change. The information desk will answer questions by phone and in person, and updates will be posted on the noticeboard outside.`,
    ],
    () => [
      `It started, as these things often do, with a rumour. By the end of the week, ${detail} was official, and ${place} began to plan for what comes next.`,
      `"I remember when this was considered impossible," said ${person}, ${role}. "Now it is simply a matter of getting on with it."`,
      `The details matter as much as the decision. ${topic} will run on a new schedule, with oversight from a panel that includes two residents and one independent auditor.`,
      `There were warnings along the way. Budget figures were revised twice, and an early draft of the plan was withdrawn after objections from nearby councils.`,
      `Still, the mood on the ground is calmer than expected. Shops, transport and local employers have adjusted quickly, and officials credit two years of quiet preparation.`,
      `What happens next depends partly on the season and partly on paperwork. A public meeting is planned for the new year, and the minutes will be published within a week.`,
      `Anyone with questions can reach the ${place} information desk, which has extended its hours through the holiday period.`,
    ],
  ];
  return variants[index % variants.length]();
}

// rank: position in the "Most read" list, or null. id a01 is the lead story; the grid shows
// the remaining unranked articles six at a time.
const SEEDS = [
  { id: "a01", section: "World", rank: null, date: "December 21, 2026", byline: "Marta Iles", place: "Port Verdan", person: "Halvard Renn", role: "chair of the harbour board", topic: "the strait crossing", detail: "The first ferries since 2023 left the quay at dawn on Thursday, carrying 214 passengers and a small brass band" },
  { id: "a02", section: "Business", rank: 1, date: "December 20, 2026", byline: "Tomas Corvin", place: "Ostrel", person: "Odessa May", role: "director of the Ostrel chamber of trade", topic: "the winter market stalls", detail: "The night market will keep its lamps until March, after traders outbid the council for the right to stay open" },
  { id: "a03", section: "World", rank: null, date: "December 20, 2026", byline: "Petra Lind", place: "the Marrow Islands", person: "Corin Vasse", role: "honourary warden of the north pier", topic: "the dusk ferry", detail: "Islanders voted 61 to 38 to keep the evening boat running through the winter" },
  { id: "a04", section: "Tech", rank: 2, date: "December 19, 2026", byline: "Anders Vo", place: "Rillfleet", person: "Mirelle Fanton", role: "chief planner of the Rillfleet transit authority", topic: "the tram extension", detail: "The new tram line to Rillfleet East opened a week early, to the delight of 4,000 regular riders" },
  { id: "a05", section: "Sports", rank: 3, date: "December 19, 2026", byline: "Juno Castellan", place: "Dunbrook", person: "Tobias Quill", role: "coach of the Dunbrook rowers", topic: "the winter cup", detail: "Dunbrook won the winter cup on a wet January-style morning, though the race was run in December and nobody minded" },
  { id: "a06", section: "Weather", rank: 4, date: "December 18, 2026", byline: "Rem Oda", place: "Selenza", person: "Anya Sorrel", role: "duty forecaster at the Selenza observatory", topic: "the coastal gales", detail: "Three days of onshore gales have passed, and the observatory says the coast is finally quiet" },
  { id: "a07", section: "Business", rank: null, date: "December 18, 2026", byline: "Sena Duval", place: "Harrowgate", person: "Edrun Hale", role: "owner of the bookshop on Mill Row", topic: "the mill conversion", detail: "The old flour mill on Mill Row will become a reading room and two hundred flats, planners confirmed on Friday" },
  { id: "a08", section: "Tech", rank: null, date: "December 18, 2026", byline: "Marta Iles", place: "Quendry", person: "Lucia Vant", role: "archivist at the Quendry public library", topic: "the archive digitisation", detail: "Every map in the Quendry archive will be online by spring, the library announced, after a decade of slow work" },
  { id: "a09", section: "World", rank: null, date: "December 17, 2026", byline: "Tomas Corvin", place: "North Ambar", person: "Bram Odo", role: "mayor of North Ambar", topic: "the border footbridge", detail: "The footbridge between North Ambar and Sile Harbour reopens on Monday after repairs twice its weight in steel" },
  { id: "a10", section: "Business", rank: null, date: "December 17, 2026", byline: "Petra Lind", place: "Ostrel", person: "Kestrel Nay", role: "treasurer of the Ostrel trawler co-operative", topic: "the harbour fees", detail: "Harbour fees will be frozen for two years after the co-operative presented 900 signatures at the docks" },
  { id: "a11", section: "Tech", rank: null, date: "December 17, 2026", byline: "Anders Vo", place: "Rillfleet", person: "Sabin Orr", role: "workshop leader at the Rillfleet makerspace", topic: "the repair café", detail: "The Rillfleet repair café has fixed its ten thousandth toaster, and threw a small party for it" },
  { id: "a12", section: "Sports", rank: null, date: "December 16, 2026", byline: "Juno Castellan", place: "Greymoor", person: "Idra Fen", role: "captain of the Greymoor fell runners", topic: "the ridge relay", detail: "Greymoor finished the ridge relay two minutes ahead of Selenza, after a final lap in freezing rain" },
  { id: "a13", section: "Weather", rank: null, date: "December 16, 2026", byline: "Rem Oda", place: "Kessling", person: "Marot Vint", role: "keeper of the Kessling basin gauges", topic: "the basin defences", detail: "The Kessling basin drains have cleared after the heaviest rains in four winters" },
  { id: "a14", section: "Business", rank: null, date: "December 16, 2026", byline: "Sena Duval", place: "Port Verdan", person: "Odessa May", role: "director of the Ostrel chamber of trade", topic: "the ferry cargo rates", detail: "Cargo rates on the Verdan crossing will fall by a fifth once the repaired bridge takes full freight traffic" },
  { id: "a15", section: "World", rank: null, date: "December 15, 2026", byline: "Petra Lind", place: "the Marrow Islands", person: "Corin Vasse", role: "honourary warden of the north pier", topic: "the lighthouse crew", detail: "The lighthouse at the Marrow Islands will keep its year-round crew after a public petition nearly doubled in a week" },
  { id: "a16", section: "Tech", rank: null, date: "December 15, 2026", byline: "Anders Vo", place: "Quendry", person: "Lucia Vant", role: "archivist at the Quendry public library", topic: "the open catalogue", detail: "Quendry's catalogue will be free to search from any device, ending a long row with the printer's guild" },
  { id: "a17", section: "Sports", rank: 5, date: "December 15, 2026", byline: "Tomas Corvin", place: "Dunbrook", person: "Tobias Quill", role: "coach of the Dunbrook rowers", topic: "the winter cup", detail: "The Dunbrook rowers will defend the winter cup in February, and have already booked the same wet morning" },
  { id: "a18", section: "Weather", rank: null, date: "December 14, 2026", byline: "Rem Oda", place: "Selenza", person: "Anya Sorrel", role: "duty forecaster at the Selenza observatory", topic: "the harbour fog", detail: "A week of harbour fog has lifted, and the Selenza pilots have revised their signals back to normal" },
  { id: "a19", section: "Sports", rank: null, date: "December 14, 2026", byline: "Juno Castellan", place: "North Ambar", person: "Edda Marle", role: "organiser of the Ambar ice derby", topic: "the ice derby", detail: "North Ambar's ice derby sold out in nine minutes, and overflow viewing has been set up at the town hall" },
  { id: "a20", section: "Tech", rank: null, date: "December 14, 2026", byline: "Marta Iles", place: "Rillfleet", person: "Sabin Orr", role: "workshop leader at the Rillfleet makerspace", topic: "the tool library", detail: "The Rillfleet tool library will lend drills and grinders free of charge from the new year" },
  { id: "a21", section: "World", rank: null, date: "December 13, 2026", byline: "Petra Lind", place: "Harrowgate", person: "Edrun Hale", role: "owner of the bookshop on Mill Row", topic: "the customs house", detail: "The old customs house in Harrowgate opens to the public for the first time in a century on Saturday" },
  { id: "a22", section: "Business", rank: null, date: "December 13, 2026", byline: "Sena Duval", place: "Ostrel", person: "Kestrel Nay", role: "treasurer of the Ostrel trawler co-operative", topic: "the dockside bakery", detail: "The dockside bakery will stay open late on market nights after a staff vote and a small loan from the co-operative" },
  { id: "a23", section: "Sports", rank: null, date: "December 13, 2026", byline: "Juno Castellan", place: "Greymoor", person: "Idra Fen", role: "captain of the Greymoor fell runners", topic: "the ridge relay", detail: "Greymoor's fell runners will train on the ridge through the winter, weather permitting, which it rarely does" },
  { id: "a24", section: "Weather", rank: null, date: "December 12, 2026", byline: "Rem Oda", place: "Kessling", person: "Marot Vint", role: "keeper of the Kessling basin gauges", topic: "the basin defences", detail: "Volunteers have spent the week sandbagging the lower Kessling path, and the basin board has thanked them by name" },
  { id: "a25", section: "Weather", rank: null, date: "December 12, 2026", byline: "Petra Lind", place: "the Marrow Islands", person: "Anya Sorrel", role: "duty forecaster at the Selenza observatory", topic: "the island winds", detail: "The island wind warning was downgraded to an advisory on Thursday, and the schools have called off no classes" },
  { id: "a26", section: "Sports", rank: null, date: "December 12, 2026", byline: "Anders Vo", place: "Port Verdan", person: "Edda Marle", role: "organiser of the Ambar ice derby", topic: "the harbour regatta", detail: "The Verdan harbour regatta has been moved to September, after December winds proved unkind to small craft" },
  { id: "a27", section: "World", rank: null, date: "December 11, 2026", byline: "Tomas Corvin", place: "North Ambar", person: "Bram Odo", role: "mayor of North Ambar", topic: "the shared river", detail: "North Ambar and Sile Harbour have signed a backup water plan after a dry autumn tested both reservoirs" },
  { id: "a28", section: "Business", rank: null, date: "December 11, 2026", byline: "Sena Duval", place: "Quendry", person: "Odessa May", role: "director of the Ostrel chamber of trade", topic: "the market square repairs", detail: "The market square in Quendry will be repaved with the old setts, exactly as they were, traders have agreed" },
  { id: "a29", section: "Tech", rank: null, date: "December 11, 2026", byline: "Marta Iles", place: "Harrowgate", person: "Sabin Orr", role: "workshop leader at the Rillfleet makerspace", topic: "the night bus tracker", detail: "The Harrowgate night bus will be tracked live from the new year, after riders gathered 1,200 signatures" },
  { id: "a30", section: "Weather", rank: null, date: "December 10, 2026", byline: "Rem Oda", place: "Dunbrook", person: "Marot Vint", role: "keeper of the Kessling basin gauges", topic: "the frost fair", detail: "The Dunbrook frost fair is back, on the stretched river, for the first time since the bridge closed" },
];

// Headlines live in their own map so each seed stays short enough to read.
const TITLES = {
  a01: "Verdan strait crossing reopens after three years of repairs",
  a02: "Ostrel night market wins the right to keep its lamps until March",
  a03: "Marrow Islands vote to keep the dusk ferry running all winter",
  a04: "Rillfleet tram extension opens a week early",
  a05: "Dunbrook take the winter cup in a morning of freezing rain",
  a06: "Coast gales finally break; Selenza observatory calls the coast quiet",
  a07: "Harrowgate's old flour mill to become a reading room and flats",
  a08: "Quendry archive goes online, map by map, after a decade of work",
  a09: "Border footbridge between North Ambar and Sile Harbour reopens Monday",
  a10: "Ostrel harbour fees frozen for two years after dockside petition",
  a11: "Rillfleet repair café fixes its ten thousandth toaster",
  a12: "Greymoor edge out Selenza by two minutes in the ridge relay",
  a13: "Kessling basin drains clear after heaviest rains in four winters",
  a14: "Verdan cargo rates to fall a fifth when bridge takes full freight",
  a15: "Marrow lighthouse keeps its year-round crew after public petition",
  a16: "Quendry catalogue goes free to search, ending a long row with printers",
  a17: "Dunbrook rowers book the same wet morning to defend the winter cup",
  a18: "Harbour fog lifts; Selenza pilots return signals to normal",
  a19: "North Ambar ice derby sells out in nine minutes",
  a20: "Rillfleet tool library to lend drills and grinders free from January",
  a21: "Harrowgate customs house opens to the public after a century",
  a22: "Dockside bakery stays open late after a staff vote and a small loan",
  a23: "Greymoor fell runners to train on the ridge all winter",
  a24: "Volunteers sandbag the lower Kessling path as the basin board thanks them",
  a25: "Island wind warning downgraded; Marrow schools keep every class",
  a26: "Verdan harbour regatta moved to September after unkind winds",
  a27: "North Ambar and Sile Harbour sign a backup water plan",
  a28: "Quendry market square to be repaved with the old setts, exactly as they were",
  a29: "Harrowgate night bus to be tracked live from the new year",
  a30: "Dunbrook frost fair returns to the stretched river",
};

export const ARTICLES = SEEDS.map((seed, index) => ({
  id: seed.id,
  section: seed.section,
  title: TITLES[seed.id],
  byline: seed.byline,
  date: seed.date,
  place: seed.place,
  topic: seed.topic,
  paragraphs: makeParagraphs(seed, index),
  mostReadRank: seed.rank,
}));
