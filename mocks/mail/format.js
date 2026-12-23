// Small formatting helpers shared by the page and the view builders.

export const FOLDER_NAMES = { inbox: "Inbox", sent: "Sent", archive: "Archive", spam: "Spam", trash: "Trash" };

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

export function esc(text) {
  return String(text).replace(
    /[&<>"']/g,
    (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c],
  );
}

// Dates are fixed strings like "2026-12-20 08:12"; no Date parsing anywhere.
// "2026-12-20 08:12" -> "Dec 20" for rows, full form in the message header.
export function formatDate(date, full = false) {
  const [dayPart, time] = String(date).split(" ");
  const [y, m, d] = dayPart.split("-").map(Number);
  if (!y || !m || !d) return String(date);
  const short = `${MONTHS[m - 1] ?? "?"} ${d}`;
  if (!full || !time) return `${short}, ${y}`;
  const [hh, mm] = time.split(":").map(Number);
  const h12 = hh % 12 === 0 ? 12 : hh % 12;
  return `${short}, ${y}, ${h12}:${String(mm ?? 0).padStart(2, "0")} ${hh < 12 ? "AM" : "PM"}`;
}

export function snippet(body) {
  return String(body).replace(/\s+/g, " ").slice(0, 120);
}

// Labels include what tells rows apart, per the spec, e.g.
// "Archive button for the message from Priya Shah about Q4 report".
export function rowLabel(verb, m) {
  return `${verb} for the message from ${m.from} about ${m.subject || "(no subject)"}`;
}

// Paragraph blocks of a message body, escaped.
export function bodyHtml(body) {
  return String(body)
    .split(/\n{2,}/)
    .map((p) => `<p>${esc(p).replace(/\n/g, "<br>")}</p>`)
    .join("");
}