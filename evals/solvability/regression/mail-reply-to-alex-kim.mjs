// Reply to Alex Kim's lunch email (not Alex Moreno): the Reply button prefills
// the recipient and subject, so only the body is typed.
export default {
  steps: [
    { click: "Open message from Alex Kim about Lunch on Friday?" },
    { click: "Reply button" },
    { type: ["Body field", "Noon works - I'll be at the noodle place by 12:15."] },
    { click: "Send button" },
  ],
};