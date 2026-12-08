import assert from "node:assert/strict";
import test from "node:test";
import { dayBoundary } from "../src/mailbox/search.ts";

test("inclusive end date follows local midnight through DST changes", () => {
  process.env.TZ = "America/New_York";
  for (const [day, hours] of [["2026-03-08", 23], ["2026-11-01", 25]]) {
    assert.equal(dayBoundary(day, true) - dayBoundary(day), hours * 3600);
    assert.equal(new Date(dayBoundary(day, true) * 1000).getHours(), 0);
  }
  assert.equal(dayBoundary(""), undefined);
  assert.ok(Number.isNaN(dayBoundary("invalid", true)));
});

test("a skipped local date does not include messages from the next day", () => {
  process.env.TZ = "Pacific/Apia";
  const nextMidnight = dayBoundary("2011-12-31");
  assert.equal(dayBoundary("2011-12-30"), nextMidnight);
  assert.equal(dayBoundary("2011-12-30", true), nextMidnight);
  assert.equal(dayBoundary("2011-12-29", true), nextMidnight);
});
