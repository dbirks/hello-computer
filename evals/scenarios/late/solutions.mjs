// The eight known regression tasks with late_bar = 3: after each of the first
// three view changes a bar slides in at the top of the content area and pushes
// the page down. The correct actions are the same as in the regression set; the
// bar appearances are interleaved to prove the tasks still solve with the bars
// present. Each app names the bar-appearance action in its own style.
import regression from "../regression/solutions.mjs";

const LATE_IDS = [
  "mail-read-q4-report",
  "mail-reply-to-alex-kim",
  "music-play-velvet-static",
  "music-play-june-paper-lanterns",
  "news-read-lead-story",
  "news-save-customs-house",
  "shop-add-travel-tin",
  "shop-wool-throw-fern10",
];

const BAR_ACTION = {
  mail: "late_bar_shown",
  news: "late_bar_shown",
  music: "late-bar-shown",
  shop: "lateBarShown",
};

// The three bars slide in around the user's actions: one before each of the
// first three actions. The server counts them in barsShown and changes nothing
// else, so the solution still lands on the goal state.
function withBars(id, actions) {
  const bar = { type: BAR_ACTION[id.split("-")[0]] };
  const out = [];
  let barsLeft = 3;
  for (const action of actions) {
    if (barsLeft > 0) {
      out.push({ ...bar });
      barsLeft -= 1;
    }
    out.push(action);
  }
  return out;
}

export default Object.fromEntries(
  LATE_IDS.map((id) => [`${id}-late`, withBars(id, regression[id])]),
);