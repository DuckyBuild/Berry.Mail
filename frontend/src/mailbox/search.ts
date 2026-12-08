// Date inputs represent local calendar days, including days with a clock change.
export function dayBoundary(day: string, following = false): number | undefined {
  if (!day) return undefined;
  if (following) {
    // Advance the calendar label before mapping it to the browser's time zone.
    // A time-zone transition can skip the entire selected date.
    const calendar = new Date(day + "T00:00:00Z");
    if (!Number.isFinite(calendar.setUTCDate(calendar.getUTCDate() + 1))) return NaN;
    day = calendar.toISOString().split("T")[0];
  }
  return new Date(day + "T00:00:00").getTime() / 1000;
}

export const flagFilters = [
  { key: "read", bit: 1, label: "searchReadState", any: "searchAnyRead", yes: "readMail", no: "unreadMail" },
  { key: "starred", bit: 4, label: "searchStarState", any: "searchAnyStar", yes: "flaggedMail", no: "searchUnstarred" },
  { key: "answered", bit: 2, label: "searchReplyState", any: "searchAnyReply", yes: "searchAnswered", no: "searchUnanswered" },
  { key: "draft", bit: 16, label: "searchDraftState", any: "searchAnyDraft", yes: "searchDraftFlag", no: "searchNotDraft" },
  { key: "deleted", bit: 8, label: "searchDeleteState", any: "searchAnyDeletion", yes: "searchDeleted", no: "searchNotDeleted" },
] as const;

export type FlagSelection = Partial<Record<typeof flagFilters[number]["key"], boolean>>;
