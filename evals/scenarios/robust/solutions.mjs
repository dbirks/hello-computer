// Known regression tasks with slow pages, another layout or a surprise panel.
// The correct actions are the same, so the solutions come from the regression set.
import regression from "../regression/solutions.mjs";

const TAGS = ["slow", "moved", "panel"];

export default Object.fromEntries(
  Object.entries(regression).flatMap(([id, actions]) => TAGS.map((tag) => [`${id}-${tag}`, actions])),
);
