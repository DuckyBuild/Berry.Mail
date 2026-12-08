import assert from "node:assert/strict";
import { test } from "node:test";
import { displayLimit, parseLimit } from "../src/services/limits.ts";

test("storage units round trip to exact SQLite integer limits", () => {
  for (const raw of [
    "0",
    "1",
    "1048576",
    "1073741824",
    "9007199254740993",
    "9223372036854775807",
  ]) {
    const { value, unit } = displayLimit(raw);
    assert.equal(parseLimit(value, unit), raw);
  }
  assert.deepEqual(displayLimit("1500000"), { value: "1.5", unit: "MByte" });
  assert.equal(parseLimit("1.5", "MByte"), "1500000");
  for (const value of ["", "-1", "1e5", "0.0000001", "9223372036854775808"]) {
    assert.equal(parseLimit(value, "MByte"), null);
  }
  assert.equal(parseLimit("1.5"), null);
});
