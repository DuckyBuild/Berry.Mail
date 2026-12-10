// scripts/berry_art.py가 부른다: SVG 파일을 투명 배경 PNG로 그린다.
//   node scripts/berry_art_render.mjs <in.svg> <out.png> <너비>x<높이>
import { createRequire } from "node:module";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
const require = createRequire(fileURLToPath(new URL("../frontend/package.json", import.meta.url)));
const { chromium } = require("playwright-core");
const [svgPath, out, size] = process.argv.slice(2);
const [width, height] = size.split("x").map(Number);
const browser = await chromium.launch({ executablePath: process.env.CHROME_PATH ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" });
try {
  const page = await browser.newPage({ viewport: { width, height }, deviceScaleFactor: 1 });
  await page.setContent(`<html><body style="margin:0;background:transparent">${readFileSync(svgPath, "utf8")}</body></html>`);
  await page.waitForTimeout(200);
  await page.screenshot({ path: out, omitBackground: true, clip: { x: 0, y: 0, width, height } });
} finally {
  await browser.close();
}
