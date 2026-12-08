import { test } from "node:test";
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { chooseLocale, translate } from "../src/services/language.ts";
const root = new URL("../src/locales/", import.meta.url);
const resources = Object.fromEntries(
  readdirSync(root).map((file) => [
    file.slice(0, -5),
    JSON.parse(readFileSync(new URL(file, root), "utf8")),
  ]),
);
const supported = Object.keys(resources);
test("user preference, browser scripts, server fallback and English", () => {
  for (const [personal, browser, server, result] of [
    ["ko", ["ja-JP"], "en", "ko"],
    [null, ["zh-HK"], "en", "zh-TW"],
    [null, ["zh-Hans-SG"], "en", "zh-CN"],
    [null, ["fr", "ja-JP"], "en", "ja"],
    [null, ["@invalid"], "ko", "ko"],
    [null, [], "xx", "en"],
  ])
    assert.equal(chooseLocale(supported, personal, browser, server), result);
});
test("all shipped resources contain translations for every English label", () => {
  assert.deepEqual(supported.sort(), ["en", "ja", "ko", "zh-CN", "zh-TW"]);
  for (const [locale, strings] of Object.entries(resources)) {
    assert.deepEqual(
      Object.keys(strings).sort(),
      Object.keys(resources.en).sort(),
      locale,
    );
    assert.ok(
      Object.values(strings).every(
        (s) => typeof s === "string" && s.trim().length,
      ),
    );
  }
  assert.equal(
    translate({ en: { test: "fallback" }, ko: {} }, "ko", "test"),
    "fallback",
  );
});
