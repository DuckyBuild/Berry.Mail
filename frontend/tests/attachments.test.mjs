import assert from "node:assert/strict";
import { test } from "node:test";
import { attachmentSelectionError as check } from "../src/mailbox/attachmentSelection.ts";

test("attachment limits include previously stored files", () => {
  const mib = 1024 * 1024;
  const file = {name: "notes", size: 2 * mib};
  assert.equal(check([{bytes: 10 * mib}], [file]), "");
  assert.equal(check([{bytes: 10 * mib + 1}], [file]), "size_limit");
  assert.equal(check([], [file, {...file, size: file.size + 1}]), "size_limit");
  const empty = {name: "empty", size: 0};
  assert.equal(check([], Array(16).fill(empty)), "");
  assert.equal(check([{bytes: 0}], Array(16).fill(empty)), "size_limit");
});

test("attachment names use UTF-8 byte length and reject control and path characters", () => {
  const validate = name => check([], [{name, size: 0}]);
  assert.equal(validate("한".repeat(80)), "");
  for (const name of ["한".repeat(81), " ", " \uFEFF\u00A0", "a/b", "a\\b", "a\u0080"]) {
    assert.equal(validate(name), "invalid_input");
  }
});
