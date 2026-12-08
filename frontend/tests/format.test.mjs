import assert from "node:assert/strict";
import test from "node:test";
import { formatBytes, formatUnit } from "../src/services/format.ts";

test("domain and server storage totals use localized decimal units", () => {
  for (const lang of ["en", "ko", "ja", "zh-CN", "zh-TW"]) {
    for (const [bytes, value, unit] of [[0, 0, "Byte"], [999, 999, "Byte"], [1250000, 1.3, "MByte"], [1e3, 1, "KByte"], [1e9, 1, "GByte"], [2e12, 2, "TByte"]]) {
      const expected = value.toLocaleString(lang) + " " + unit;
      assert.equal(formatBytes(bytes, lang), expected);
    }
  }
});

test("mailbox storage retains individual bytes above the JavaScript safe integer limit", () => {
  assert.match(formatUnit(9007199254740993n, "byte", "en"), /^9,007,199,254,740,993\D/);
});
