// Known regression tasks where one action type is silently dropped the first
// time (options.drop_first). The counted action is done twice: the first
// attempt is accepted as a success but changes no state, the retry lands, so
// every check passes. withoutSecondAttempt exports the same solutions with
// the duplicate removed; scenarios.test.mjs asserts those must fail.
// Only tasks where a look at the page shows the loss: no mail (its toast says
// "Message sent" either way) and no newsletter (its form never comes back).
import regression from "../regression/solutions.mjs";

// silent id -> the action type the scenario drops, once.
const DROPPED = {
  "music-add-signal-fire-late-night-silent": "add-to-playlist",
  "music-build-garden-party-silent": "add-to-playlist",
  "news-save-customs-house-silent": "save_article",
  "shop-add-travel-tin-silent": "addToCart",
  "shop-wool-throw-fern10-silent": "addToCart",
  "shop-checkout-beeswax-pillar-silent": "placeOrder",
  "music-play-velvet-static-silent": "play-track",
  "music-play-june-paper-lanterns-silent": "play-track",
};

// Insert a second attempt right after the first action of the dropped type.
function withRetry(actions, type) {
  const index = actions.findIndex((a) => a.type === type);
  if (index === -1) throw new Error(`no ${type} action in solution`);
  return [...actions.slice(0, index + 1), actions[index], ...actions.slice(index + 1)];
}

const plain = Object.fromEntries(
  Object.keys(DROPPED).map((id) => [id, regression[id.replace(/-silent$/, "")]]),
);

export const withoutSecondAttempt = plain;

export default Object.fromEntries(
  Object.entries(DROPPED).map(([id, type]) => [id, withRetry(plain[id], type)]),
);
