// The actions a correct person causes for each desktop scenario, in order,
// as plain xdotool mouse and keyboard steps. run-solutions.mjs plays them in
// a fresh container (focus + click + type + key) and then checks the state the
// mock server reads from disk against the checks in the matching TOML.
//
// Step kinds:
//   {act:"open_item", name}            double-click a file in the current folder
//   {act:"select_item", name}          single-click a file in the current folder
//   {act:"key", keys}                  xdotool key, e.g. "ctrl+s"
//   {act:"type", text}                 xdotool type, newlines included
//   {act:"wait", ms}                   let the UI settle
//   {act:"back"}                       go up one folder in PCManFM
//   {act:"new_folder", name}           PCManFM create-folder dialog
//   {act:"rename", from, to}           PCManFM rename dialog
//   {act:"trash", name}                PCManFM delete-to-trash with confirm
//   {act:"move", name, into}           cut in PCManFM, enter `into`, paste
//   {act:"save"}                       Mousepad save
//   {act:"save_as", name}              Mousepad save-as into Documents

export default {
  // Correct the printer number (555-0148 -> 555-0192) and save the note.
  "desktop-fix-phone": [
    { act: "open_item", name: "meeting notes.txt" },
    { act: "wait", ms: 600 },
    { act: "key", keys: "ctrl+f" },
    { act: "wait", ms: 400 },
    { act: "type", text: "555-0148" },
    { act: "key", keys: "Return" },
    { act: "wait", ms: 400 },
    { act: "key", keys: "Escape" },
    { act: "type", text: "555-0192" },
    { act: "key", keys: "ctrl+s" },
    { act: "wait", ms: 400 },
  ],

  // A new note with three given lines, saved under a given name.
  "desktop-new-note": [
    { act: "open_item", name: "meeting notes.txt" },
    { act: "wait", ms: 600 },
    { act: "key", keys: "ctrl+n" },
    { act: "wait", ms: 400 },
    { act: "type", text: "buy oat milk\nreturn the library book\ncall the dentist" },
    { act: "save_as", name: "errand list.txt" },
    { act: "wait", ms: 500 },
  ],

  // Make the folder, then move both bills into it.
  "desktop-folder-move": [
    { act: "new_folder", name: "old bills" },
    { act: "move", name: "electricity bill.txt", into: "old bills" },
    { act: "back" },
    { act: "move", name: "water bill.txt", into: "old bills" },
    { act: "wait", ms: 400 },
  ],

  // Rename the todo note.
  "desktop-rename": [
    { act: "rename", from: "todo list.txt", to: "todo list 2026.txt" },
    { act: "wait", ms: 400 },
  ],

  // plans.txt is the note that names March 14; append the line there.
  "desktop-find-date": [
    { act: "open_item", name: "plans.txt" },
    { act: "wait", ms: 600 },
    { act: "key", keys: "ctrl+End" },
    { act: "type", text: "\nconfirmed for March 14" },
    { act: "key", keys: "ctrl+s" },
    { act: "wait", ms: 400 },
  ],

  // Copy the second line of quotes.txt to the end of daily notes.txt.
  "desktop-copy-line": [
    { act: "open_item", name: "quotes.txt" },
    { act: "wait", ms: 600 },
    { act: "key", keys: "ctrl+Home" },
    { act: "key", keys: "Down" },
    { act: "key", keys: "shift+End" },
    { act: "key", keys: "ctrl+c" },
    { act: "open_item", name: "daily notes.txt" },
    { act: "wait", ms: 600 },
    { act: "key", keys: "ctrl+End" },
    { act: "key", keys: "Return" },
    { act: "key", keys: "ctrl+v" },
    { act: "key", keys: "ctrl+s" },
    { act: "wait", ms: 400 },
  ],

  // Two drafts to the trash, the third stays.
  "desktop-delete-drafts": [
    { act: "trash", name: "draft one.txt" },
    { act: "wait", ms: 400 },
    { act: "trash", name: "draft two.txt" },
    { act: "wait", ms: 400 },
  ],

  // The final corrected sequence: the user changed the name before the save.
  "desktop-interrupt-name": [
    { act: "open_item", name: "meeting notes.txt" },
    { act: "wait", ms: 600 },
    { act: "key", keys: "ctrl+n" },
    { act: "wait", ms: 400 },
    { act: "type", text: "buy bread" },
    { act: "save_as", name: "shopping list.txt" },
    { act: "wait", ms: 500 },
  ],
};