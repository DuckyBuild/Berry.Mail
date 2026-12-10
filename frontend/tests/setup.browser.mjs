import assert from "node:assert/strict";
import { spawn, execFileSync } from "node:child_process";
import { copyFileSync, mkdtempSync, rmSync, readFileSync, writeFileSync, existsSync } from "node:fs";
import { createHmac, createHash, X509Certificate } from "node:crypto";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { chromium } from "playwright-core";

const measureSetup = process.argv.includes("--measure-setup");
if (measureSetup && process.argv.includes("--remote")) throw Error("Setup timing requires local mode");
const dir = mkdtempSync(join(tmpdir(), "rmail-browser-"));
const binaryName = process.platform === "win32" ? "mailserver.exe" : "mailserver";
const sourceBinary = resolve(process.env.RMAIL_BINARY ?? join("../target/release", binaryName));
const server = join(dir, binaryName);
let backupRecipient;
const recoveryKey = join(dir, "recovery.key");
let browser, proc, exited, smtpPort, imapsPort;
const relay = createServer(socket => socket.end("421 4.3.2 Retry later\r\n"));
const identity = join(dir, "data", "certificates", "dashboard-local.pem");
async function start(remote = false) {
  const hasIdentity = existsSync(identity);
  proc = spawn(
    server,
    [
      "run",
      ...(backupRecipient ? ["--backup-recipient", backupRecipient, "--scheduled-backup-recipient", backupRecipient] : []),
      ...(measureSetup ? [] : ["--relay-host","127.0.0.1","--relay-port",String(relay.address().port)]),
      "--data-dir",
      join(dir, "data"),
      "--smtp-listen","127.0.0.1:0",
      "--https-listen",
      "127.0.0.1:0",
      ...(hasIdentity ? ["--imaps-listen","127.0.0.1:0","--tls-cert",identity,"--tls-key",identity] : []),
      ...(remote ? ["--remote-dashboard"] : []),
    ],
    { stdio: ["ignore", "ignore", "pipe"] },
  );
  exited = new Promise((resolve) => proc.once("exit", resolve));
  return new Promise((resolve, reject) => {
    const timer = setTimeout(
      () => reject(Error("HTTPS readiness timeout")),
      10000,
    );
    let logs = "";
    proc.stderr.on("data", (chunk) => {
      logs += chunk;
      const m = /(?:Local|Remote) HTTPS listener bound[^\n]*?127\.0\.0\.1:(\d+)/.exec(
        logs,
      );
      const smtp = /Mail listener bound[^\n]*?127\.0\.0\.1:(\d+)/.exec(logs);
      if(smtp) smtpPort=Number(smtp[1]);
      const imap = /IMAP listener bound[^\n]*?127\.0\.0\.1:(\d+)/.exec(logs);
      if(imap) imapsPort=Number(imap[1]);
      if (m && smtp && (!hasIdentity || imap)) {
        clearTimeout(timer);
        resolve("https://127.0.0.1:" + m[1]);
      }
    });
    proc.once("error", (err) => {
      clearTimeout(timer);
      reject(err);
    });
    proc.once("exit", () => {
      clearTimeout(timer);
      reject(Error("Server exited before HTTPS readiness: " + logs));
    });
  });
}
async function stop() {
  if (proc && proc.exitCode === null) {
    proc.kill();
    await exited;
  }
  proc = undefined;
}
async function run() {
  // Use one build for every restart, backup and CLI check in this fixture.
  copyFileSync(sourceBinary, server);
  if (!measureSetup) backupRecipient = execFileSync(server, ["backup-keygen", recoveryKey], {encoding:"utf8"}).trim();
  if (!measureSetup) await new Promise((resolve,reject)=>relay.once("error",reject).listen(0,"127.0.0.1",resolve));
  const started = performance.now();
  const seconds = () => Number(((performance.now() - started) / 1000).toFixed(3));
  const localUrl = await start();
  const certificate = new X509Certificate(
    readFileSync(identity),
  );
  assert.equal(certificate.checkIP("127.0.0.1"), "127.0.0.1");
  const publicKey = certificate.publicKey.export({ type: "spki", format: "der" });
  const pin = createHash("sha256").update(publicKey).digest("base64");
  browser = await chromium.launch({
    executablePath: process.env.RMAIL_BROWSER ?? chromium.executablePath(),
    args: ["--ignore-certificate-errors-spki-list=" + pin],
  });
  const context = await browser.newContext({
    locale: "en-US",
    viewport: { width: 390, height: 844 },
  });
  const page = await context.newPage(),
    errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  async function heading(name) {
    await page.getByRole("heading", { name, exact: true }).waitFor();
  }
  // 좁은 화면에서는 레일 항목이 아래 탭 막대(링크)나 '더 보기' 시트(단추)로 옮겨 간다.
  // 단추가 없으면 탭 막대 링크, 그다음 시트 순으로 찾는다.
  async function viaTabBar(name) {
    const tabBar = page.locator("nav.TabBar");
    if (!(await tabBar.isVisible())) return false;
    const tab = tabBar.getByRole("link", { name, exact: true });
    if (await tab.count()) {
      await tab.click();
      return true;
    }
    const sheet = page.getByRole("dialog");
    if (!(await sheet.isVisible())) await tabBar.locator("[aria-haspopup=dialog]").click();
    const item = sheet.getByRole("button", { name, exact: true });
    if (!(await item.count())) {
      await sheet.getByRole("button", { name: /^(Close|닫기|閉じる|关闭|關閉)$/ }).click();
      return false;
    }
    await item.click();
    return true;
  }
  async function click(name) {
    const button = page.getByRole("button", { name, exact: true });
    try {
      await button.first().waitFor({ timeout: 2000 });
    } catch {
      if (await viaTabBar(name)) return;
    }
    await button.click();
  }
  async function domainList() {
    await page.getByRole("button", {name:"Domain list", exact:true}).click();
    await heading("Domains");
  }
  async function openDomain(name) {
    await page.getByRole("button", { name, exact: true }).click();
    await heading("Domain status");
  }
  async function menu(name) {
    if (await viaTabBar(name)) return;
    await page.getByRole("navigation", { name: "Main menu" }).getByRole("link", { name, exact: true }).click();
  }
  const remoteMode = process.argv.includes("--remote");
  const mailResourceRequests = [];
  await page.route("https://mail-image.invalid/**", async route => {
    mailResourceRequests.push(route.request().url());
    assert.equal((await route.request().allHeaders()).referer, undefined);
    return route.fulfill({contentType:"image/png",body:Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aP1sAAAAASUVORK5CYII=","base64")});
  });
  const requests = [];
  let token;
  if (remoteMode) {
    await stop();
    const remoteUrl = await start(true);
    token = readFileSync(join(dir, "data", "keys", "remote-setup.token"), "utf8").trim();
    page.on("request", request => requests.push(request.url()));
    await page.goto(remoteUrl + "/dashboard/#setup-token=" + token);
    await heading("Create administrator");
    assert.equal(new URL(page.url()).hash, "");
    await page.goto(remoteUrl + "/dashboard");
    await page.getByLabel("One-time setup token").fill(token);
  } else {
    if (process.argv.includes("--audit-pages")) {
      let release;
      const gate = new Promise(resolve => { release = resolve; });
      await page.route("**/api/setup", async route => { await gate; await route.continue(); }, {times:1});
      await page.goto(localUrl);
      try {
        const message = page.getByRole("progressbar", {name:"Loading…"});
        await message.waitFor();
        for (const width of [390, 1200]) {
          await page.setViewportSize({width, height:844});
          const box = await message.boundingBox();
          assert.deepEqual(box, {x:0, y:0, width, height:844});
          assert.equal(await page.locator(".shell").isVisible(), true);
          assert.equal(await page.locator(".shell").evaluate(shell => shell.inert), true);
          assert.ok(await message.evaluate(el => {
            const ctx = document.createElement("canvas").getContext("2d");
            ctx.fillStyle = getComputedStyle(el).backgroundColor;
            ctx.fillRect(0,0,1,1);
            const alpha = ctx.getImageData(0,0,1,1).data[3];
            return alpha > 0 && alpha < 255;
          }));
          const berry = await message.locator("svg").boundingBox();
          const track = await message.locator(".track").boundingBox();
          assert.ok(Math.abs(berry.x + berry.width / 2 - width / 2) < 1);
          assert.ok(Math.abs((berry.y + track.y + track.height) / 2 - 422) < 1);
        }
        for (const weight of [400,700]) {
          assert.ok(await page.evaluate(async w => (await document.fonts.load(w + ' 16px D2Coding', '불러오는 중')).length > 0, weight));
        }
      } finally { release(); }
    } else await page.goto(localUrl);
  }
  await heading("Create administrator");
  assert.equal(new URL(page.url()).hash, "");
  const wizardSeconds = seconds();
  if (!measureSetup) {
    await page.emulateMedia({colorScheme:"light"});
    await click("Appearance");
    assert.equal(await page.locator("html").getAttribute("data-theme"), "light");
    await page.getByRole("menuitemradio", {name:"Blueberry", exact:true}).click();
    assert.equal(await page.locator("html").evaluate(el => getComputedStyle(el).colorScheme), "dark");
    if (!remoteMode) {
      await page.reload();
      await heading("Create administrator");
      assert.equal(await page.locator("html").getAttribute("data-theme"), "dark");
    }
    await click("Appearance");
    await page.getByRole("menuitemradio", {name:"Raspberry", exact:true}).click();
    assert.equal(await page.locator("html").getAttribute("data-theme"), "raspberry");
    assert.equal(await page.locator("html").evaluate(el => getComputedStyle(el).colorScheme), "dark");
    await click("Appearance");
    await page.getByRole("menuitemradio", {name:"Strawberry", exact:true}).click();
    assert.equal(await page.locator("html").getAttribute("data-theme"), "light");
    async function browserLanguage(tag) {
      await page.evaluate(value => {
        Object.defineProperty(navigator, "languages", { configurable: true, value: [value] });
        window.dispatchEvent(new Event("languagechange"));
      }, tag);
    }
    await browserLanguage("ja-JP");
    await heading("管理者アカウントを作成");
    await browserLanguage("en-US");
    await heading("Create administrator");
    await click("Language");
    await page.getByRole("menuitemradio", { name: "日本語" }).click();
    await heading("管理者アカウントを作成");
    await browserLanguage("en-US");
    assert.equal(await page.locator("html").getAttribute("lang"), "ja");
    for (const width of [390, 768, 1280]) {
      await page.setViewportSize({ width, height: 844 });
      for (const colorScheme of ["light", "dark"]) {
        await page.emulateMedia({ colorScheme });
        for (const size of [100, 200]) {
          await page.evaluate(
            (v) => (document.documentElement.style.fontSize = v + "%"),
            size,
          );
          assert.ok(
            await page.evaluate(() => {
              const card = document.querySelector("article");
              return (
                document.documentElement.scrollWidth <= innerWidth &&
                card.scrollWidth <= card.clientWidth
              );
            }),
            "Layout overflow at " + [width, colorScheme, size].join("/"),
          );
        }
      }
    }
    await page.setViewportSize({ width: 390, height: 844 });
    await page.evaluate(() => (document.documentElement.style.fontSize = "100%"));
    await click("言語");
    await page
      .getByRole("menuitemradio", { name: "English", exact: true })
      .click();
  }
  await page.getByLabel("Username", { exact: true }).fill("root");
  await page
    .getByLabel("Password", { exact: true })
    .fill("browser setup passphrase");
  if (!measureSetup) {
    await click("Show password");
    assert.equal(
      await page.getByLabel("Password", { exact: true }).getAttribute("type"),
      "text",
    );
    await click("Hide password");
  }
  await click("Create administrator");
  await heading("Dashboard");
  assert.equal(await page.locator("header.top h1").count(),0);
  await page.getByRole("heading", {name:"Mail server", exact:true}).locator("svg").waitFor();
  await menu("MailBox");
  await heading("MailBox");
  const originalViewport = page.viewportSize();
  for (const width of [390, 1200]) {
    await page.setViewportSize({width, height:844});
    assert.equal(await page.locator("header.top h1").count(),0);
    const bounds = await page.locator("article").evaluate(article => {
      const nav = article.querySelector(".mail-layout nav");
      if (getComputedStyle(nav).borderInlineEndWidth === "0px") throw Error("Missing mailbox divider");
      const dropdown = nav.querySelector(".DesignDropdownButton button").getBoundingClientRect();
      const inbox = nav.querySelector(".DesignNavList button").getBoundingClientRect();
      if (dropdown.bottom > inbox.top || Math.abs(dropdown.left - inbox.left) > 2) throw Error("Folder selector alignment");
      const right = node => node.getBoundingClientRect().right;
      const layout = article.querySelector(".DesignCard .mail-layout");
      return [right(layout) - parseFloat(getComputedStyle(layout).paddingRight),
        right(layout.querySelector("section"))];
    });
    assert.ok(Math.max(...bounds) - Math.min(...bounds) < 2);
    const layout = page.locator(".mail-layout");
    const {height:baseHeight, width:baseWidth} = await layout.boundingBox();
    const listWidth = (await layout.locator("section").boundingBox()).width;
    assert.ok(baseHeight >= 10 * 44);
    for (const folder of ["Outbox", "Sent", "Spam", "Trash", "Inbox"]) {
      await click(folder);
      const region = page.getByRole("region", {name:folder,exact:true});
      const empty = region.getByText("This folder is empty.");
      await empty.waitFor();
      const list = await region.boundingBox(), label = await empty.boundingBox();
      assert.ok(Math.abs(label.x + label.width/2 - list.x - list.width/2) < 1);
      assert.ok(Math.abs(label.y + label.height/2 - list.y - list.height/2) < 1);
      const card = await layout.boundingBox();
      assert.equal(card.height, baseHeight);
      assert.equal(card.width, baseWidth);
      assert.equal(list.width, listWidth);
    }
  }
  await page.setViewportSize(originalViewport);
  await page.getByRole("region",{name:"Inbox",exact:true}).waitFor();
  await click("Sent");
  await page.getByRole("region",{name:"Sent",exact:true}).waitFor();
  await page.getByText("This folder is empty.",{exact:true}).waitFor();
  await menu("Dashboard");
  await page.reload();
  await heading("Dashboard");
  if(process.argv.includes("--queue-retry-button")){
    await menu("Queue");
    await page.getByLabel("Initial delay (minutes)").waitFor();
    assert.equal(await page.getByRole("button",{name:"Retry policy",exact:true}).count(),0);
    const retry=page.getByRole("button",{name:"Retry",exact:true});
    await retry.waitFor();
    assert.ok(await retry.isDisabled());
    for(const width of [390,1200]){
      await page.setViewportSize({width,height:844});
      assert.ok(await retry.evaluate(el=>Math.abs(el.getBoundingClientRect().right-el.closest(".state-row").getBoundingClientRect().right)<2));
    }
    return;
  }
  if(process.argv.includes("--audit-pages")){
    for(const width of [390,1200]){
      await page.setViewportSize({width,height:420});
      const layout=await page.locator(".scroll").evaluate(panel=>{
        const header=panel.querySelector("header.top"),bar=panel.querySelector("nav.TabBar");
        const initialTop=header.getBoundingClientRect().top,barTop=bar.getBoundingClientRect().top;
        panel.scrollTop=header.offsetHeight+40;
        const result={offset:panel.scrollTop,headerShift:initialTop-header.getBoundingClientRect().top,
          visibleBottom:header.getBoundingClientRect().bottom,barShift:bar.getBoundingClientRect().top-barTop};
        panel.scrollTop=0;
        return result;
      });
      assert.ok(layout.offset>0 && Math.abs(layout.headerShift-layout.offset)<1 && layout.visibleBottom<=0);
      assert.equal(layout.barShift,0);
    }
    const graph = page.locator(".TrafficChart .area").first();
    for (const width of [390, 1200]) {
      await page.setViewportSize({width, height: 844});
      for (const column of [graph.locator(".column").first(), graph.locator(".column").last()]) {
        await column.hover({position: {x: 2, y: 145}});
        const tip = graph.locator(".tip");
        await tip.waitFor();
        const box = await graph.boundingBox(), popup = await tip.boundingBox();
        assert.ok(popup.x >= box.x - 1 && popup.x + popup.width <= box.x + box.width + 1);
        assert.ok(Math.abs(popup.y + popup.height - (box.y + 145)) <= 16);
      }
    }
    await page.locator("dt").filter({hasText:/^CPU$/}).waitFor();
    assert.equal(await page.locator(".overview").getByRole("button",{name:"Refresh",exact:true}).count(),0);
    const updated=page.locator(".overview > .updated:last-child");
    for (const width of [390, 1200]) {
      await page.setViewportSize({width, height:844});
      const offset = await updated.evaluate(row => {
        const bounds = row.closest(".overview").getBoundingClientRect();
        return (row.firstElementChild.getBoundingClientRect().left + row.lastElementChild.getBoundingClientRect().right - bounds.left - bounds.right) / 2;
      });
      assert.ok(Math.abs(offset) < 1);
    }
    assert.equal((await updated.innerText()).replace(/\s+/g," ").trim(),
      (await updated.locator("time").innerText())+" Updated");
    await page.getByRole("link",{name:"Dashboard",exact:true}).waitFor();
    for(const width of [900,1200]){
      await page.setViewportSize({width,height:844});
      assert.equal((await page.locator("nav.TabBar ul").boundingBox()).width,600);
    }
    await page.setViewportSize({width:390,height:844});
    assert.ok((await page.locator("nav.TabBar ul").boundingBox()).width<390);
    await page.locator("nav.TabBar a[href='#audit']").waitFor({state:"detached"});
    await page.route("**/api/audit/search?*",async route=>{
      const params=new URL(route.request().url()).searchParams;
      assert.equal(params.get("limit"),"10");
      const first=Number(params.get("after")) || 22;
      const action=route.request().postDataJSON().action || "domain_created";
      const items=Array.from({length:Math.min(10,first-1)},(_,i)=>({
        id:first-i-1,occurred:1,actor:"admin",action,subject:"domain-"+(first-i-1)
      }));
      await route.fulfill({json:{items,next:first>11?items.at(-1).id:null}});
    });
    const widths=[390,1440], dashboardBounds=new Map();
    for(const width of widths){
      await page.setViewportSize({width,height:844});
      dashboardBounds.set(width,await page.locator("article.wide").boundingBox());
    }
    await menu("Logs");
    const rows=page.locator(".AuditEvents li");
    await rows.nth(9).waitFor();
    for(const width of widths){
      await page.setViewportSize({width,height:844});
      const article=page.locator("article.wide"), bounds=await article.boundingBox();
      assert.equal(bounds.x,dashboardBounds.get(width).x);
      assert.equal(bounds.width,dashboardBounds.get(width).width);
      assert.ok(await article.evaluate(el=>el.scrollWidth<=el.clientWidth+1));
    }
    assert.equal(await rows.count(),10);
    await click("Next page");
    await rows.first().filter({hasText:"domain-11"}).waitFor();
    await click("Next page");
    await page.getByText(/admin · Created domain · domain-1$/).waitFor();
    assert.equal(await rows.count(),1);
    await click("Previous page");
    await rows.nth(9).waitFor();
    assert.equal(await rows.count(),10);
    const angle=await page.locator("img.StampMark").evaluate(el=>{
      const m=new DOMMatrix(getComputedStyle(el).transform);
      return Math.round(Math.atan2(m.b,m.a)*180/Math.PI);
    });
    assert.equal(angle,-15);
    return;
  }
  if(process.argv.includes("--security-pages")){
    const more=page.locator("nav.TabBar button[aria-haspopup=dialog]");
    assert.equal(await more.locator("svg").count(),1);
    assert.equal((await more.innerText()).trim(),"");
    assert.ok(await more.getAttribute("aria-label"));
    for (const width of [390,1200]) {
      await page.setViewportSize({width,height:844});
      const links=page.locator("nav.TabBar a");
      assert.ok(await links.count());
      assert.equal(await links.filter({hasText:"Spam"}).count(),0);
      for(const link of await links.all()){
        assert.equal(await link.locator("svg + .text").count(),1);
        assert.ok(await link.getAttribute("aria-label"));
        assert.equal(await link.locator(".text").isVisible(),width>600);
        assert.ok(await link.locator("svg").isVisible());
      }
      assert.ok(await page.locator("nav.TabBar ul").evaluate(el=>el.scrollWidth<=el.clientWidth+1));
      await more.click();
      const sheet=page.getByRole("dialog");
      await sheet.getByRole("button",{name:"Spam",exact:true}).waitFor();
      await sheet.getByRole("button",{name:"Sign out",exact:true}).waitFor();
      await sheet.evaluate(async el=>{await Promise.all(el.getAnimations().map(a=>a.finished))});
      const barRect=await page.locator("nav.TabBar ul").boundingBox();
      const sheetRect=await sheet.boundingBox();
      assert.ok(sheetRect.y+sheetRect.height < barRect.y);
      for(const axis of ["x","width"]) assert.ok(Math.abs(barRect[axis]-sheetRect[axis])<2,axis+" "+JSON.stringify([barRect,sheetRect]));
      const actions=await sheet.locator("li button").allTextContents();
      assert.deepEqual(actions.slice(-3).map(s=>s.trim()),["Backups","Account","Sign out"]);
      await sheet.getByRole("button",{name:"Close",exact:true}).click();
    }
    await page.setViewportSize({width:390,height:844});

    for(const resource of ["sessions","login-history"]){
      await page.route("**/api/preferences/"+resource+"?*",async route=>{
        const params=new URL(route.request().url()).searchParams;
        assert.equal(params.get("limit"),"10");
        const start=Number(params.get("after")??22)-1;
        const items=Array.from({length:Math.min(start,10)},(_,i)=>({
          id:start-i,source:"web",created:1,expires:100,current:false,occurred:1,success:true
        }));
        await route.fulfill({json:{items,next:start>10?items.at(-1).id:null}});
      });
    }
    await menu("Account");
    const sessions=page.getByRole("region",{name:"Active sessions"});
    const history=page.getByRole("region",{name:"Login history"});
    const next=region=>region.getByRole("button",{name:"Next page"});
    await sessions.locator(".item").nth(9).waitFor();
    await next(sessions).click();
    await sessions.getByText("Web · #11",{exact:true}).waitFor();
    await next(sessions).click();
    await sessions.getByText("Web · #1",{exact:true}).waitFor();
    assert.equal(await sessions.locator(".item").count(),1);
    assert.equal(await next(sessions).isEnabled(),false);
    assert.equal(await history.getByRole("button",{name:"Previous page"}).isEnabled(),false);
    await next(history).click();
    await history.getByRole("button",{name:"Previous page"}).click();
    await sessions.getByRole("button",{name:"Previous page"}).click();
    await sessions.getByText("Web · #11",{exact:true}).waitFor();
    assert.equal(await sessions.locator(".item").count(),10);
    return;
  }
  await menu("Domains");
  await heading("Domains");
  const emptyMessage=page.getByText("No domains are assigned to you.", {exact:true});
  await emptyMessage.waitFor();
  for(const width of [390,1200]){
    await page.setViewportSize({width,height:844});
    const centered=await emptyMessage.evaluate(message=>{
      const list=message.parentElement, rect=list.getBoundingClientRect();
      const button=list.querySelector(".domain-register button").getBoundingClientRect();
      const text=message.getBoundingClientRect();
      return Math.abs(text.left+text.right-rect.left-rect.right)<2 &&
        Math.abs(button.top-text.bottom-parseFloat(getComputedStyle(list).rowGap))<2 && Math.abs(button.left+button.right-rect.left-rect.right)<2 && Math.abs(text.top+button.bottom-rect.top-rect.bottom)<2 && rect.height>innerHeight/2;
    });
    assert.ok(centered);
  }
  await page.setViewportSize({width:390,height:844});
  await click("Add domain");
  await heading("Add domain");
  await page.getByRole("dialog").getByRole("button",{name:"Close",exact:true}).click();
  await heading("Domains");
  await click("Add domain");
  const wizard=page.getByRole("dialog");
  await wizard.getByLabel("Domain name").fill("browser.example");
  await wizard.getByRole("button",{name:"Next",exact:true}).click();
  await wizard.getByRole("heading",{name:"DNS configuration"}).waitFor();
  if(process.argv.includes("--domain-wizard")){
    await wizard.getByText(/Cloudflare.*DNS.only/i).waitFor();
    await wizard.getByText("SPF policy",{exact:true}).waitFor();
    await wizard.getByText(/This domain sends through an SMTP relay/).waitFor();
    await wizard.getByRole("cell",{name:"MX",exact:true}).waitFor();
    await wizard.getByLabel("Mail server hostname").fill("mail.browser.example");
    await wizard.getByRole("button",{name:"Save and generate records"}).click();
    await wizard.getByRole("status").filter({hasText:"DNS settings saved"}).waitFor();
    await wizard.getByRole("table").waitFor();
    await page.setViewportSize({width:390,height:420});
    const header=wizard.locator("header");
    const beforeScroll=await header.boundingBox();
    const scrolled=await wizard.locator(".wizard").evaluate(panel=>{
      panel.scrollTop=panel.scrollHeight;
      return panel.scrollTop;
    });
    assert.ok(scrolled>0);
    assert.equal((await header.boundingBox()).y,beforeScroll.y);
    assert.ok(await header.getByRole("button",{name:"Close"}).isVisible());
    await page.setViewportSize({width:390,height:844});
    await context.grantPermissions(["clipboard-read","clipboard-write"]);
    const mx=wizard.getByRole("row").filter({has:page.getByRole("cell",{name:"MX",exact:true})});
    await mx.getByRole("button",{name:"mail.browser.example.",exact:true}).click();
    assert.equal(await page.evaluate(()=>navigator.clipboard.readText()),"mail.browser.example.");
    assert.equal(await mx.locator(".copy-cell.copied").innerText(),"mail.browser.example.");
    assert.equal(await mx.locator(".copy-cell:not(.copied)").count(),1);
    await wizard.getByRole("button",{name:"Back",exact:true}).click();
    await wizard.getByRole("button",{name:"Next",exact:true}).click();
    await wizard.getByRole("table").waitFor();
    await wizard.getByRole("button",{name:"Next",exact:true}).click();
    await wizard.getByLabel("Mailbox name").fill("alice");
    await wizard.getByLabel("Password",{exact:true}).fill("browser user passphrase");
    assert.equal(await wizard.getByLabel("External recipient email").getAttribute("required"),null);
    assert.ok(await wizard.getByRole("button",{name:"Create mail account",exact:true}).isEnabled());
    await wizard.getByLabel("External recipient email").fill("tester@fixture.example");
    const response=page.waitForResponse(r=>r.url().endsWith("/mail-test"));
    await wizard.getByRole("button",{name:"Create account and send test"}).click();
    const sent=await response;
    assert.equal(sent.status(),200,await sent.text());
    const {marker}=await sent.json();
    const checking=page.waitForResponse(r=>r.url().endsWith("/mail-test"));
    await wizard.getByRole("button",{name:"Check for reply"}).click();
    const checked=await checking;
    assert.equal(checked.status(),200,await checked.text());
    await wizard.getByText("No matching reply in the inbox yet.").waitFor();
    execFileSync(process.platform==="win32"?"python":"python3",["-c",[
      "import smtplib,sys","from email.message import EmailMessage",
      "m=EmailMessage();m['From']='tester@fixture.example';m['To']='alice@browser.example';m['Subject']='Re: Berry delivery test '+sys.argv[2];m.set_content('test reply')",
      "with smtplib.SMTP('127.0.0.1',int(sys.argv[1])) as c: c.send_message(m)"
    ].join("\n"),String(smtpPort),marker]);
    await wizard.getByRole("button",{name:"Check for reply"}).click();
    await wizard.getByText("Reply found in the inbox.").waitFor();
    await wizard.getByRole("button",{name:"Finish"}).click();
    const register=page.locator(".domain-list + .domain-register");
    await register.waitFor();
    assert.ok(await register.evaluate(node=>Math.abs(node.getBoundingClientRect().top-node.previousElementSibling.getBoundingClientRect().bottom-parseFloat(getComputedStyle(node.parentElement).rowGap))<2));
    await openDomain("browser.example");
    await domainList();
    await click("Add domain");
    await wizard.getByLabel("Domain name").fill("disposable.example");
    await wizard.getByRole("button",{name:"Next",exact:true}).click();
    await wizard.getByRole("heading",{name:"DNS configuration"}).waitFor();
    await wizard.getByRole("button",{name:"Close",exact:true}).click();
    const cards = page.locator(".domain-list button.open");
    await cards.nth(1).waitFor();
    const before = await cards.allTextContents();
    assert.equal(before.length, 2);
    await cards.nth(0).dragTo(cards.nth(1));
    assert.deepEqual(await cards.allTextContents(), before.reverse());
    await page.reload();
    await cards.first().waitFor();
    assert.deepEqual(await cards.allTextContents(), before);
    await openDomain("disposable.example");
    await click("Delete domain");
    const deletion=page.getByRole("dialog",{name:"Delete domain"});
    const confirm=deletion.getByRole("button",{name:"Delete domain"});
    await deletion.getByRole("button",{name:"Copy · disposable.example"}).click();
    await deletion.getByRole("button",{name:"Copied to clipboard. · disposable.example"}).waitFor();
    assert.equal(await deletion.getByRole("status").count(),0);
    assert.equal(await page.evaluate(()=>navigator.clipboard.readText()),"disposable.example");
    assert.equal(await confirm.isEnabled(),false);
    await deletion.getByLabel("Domain name").fill("wrong.example");
    assert.equal(await confirm.isEnabled(),false);
    await deletion.getByRole("button",{name:"Cancel"}).click();
    await click("Delete domain");
    assert.equal(await deletion.getByLabel("Domain name").inputValue(),"");
    await deletion.getByLabel("Domain name").fill("disposable.example");
    await confirm.click();
    await heading("Domains");
    assert.equal(await page.getByRole("button",{name:"disposable.example",exact:true}).count(),0);
    assert.deepEqual(errors,[]);
    return;
  }
  await wizard.getByRole("button",{name:"Close",exact:true}).click();
  await openDomain("browser.example");
  const firstAccounts=page.locator("#domain-accounts");
  await firstAccounts.getByLabel("Mailbox name").fill("alice");
  await firstAccounts.getByLabel("Password",{exact:true}).fill("browser user passphrase");
  await firstAccounts.getByRole("button",{name:"Create mail account"}).click();
  await firstAccounts.getByText("alice@browser.example",{exact:true}).waitFor();
  if(process.argv.includes("--admin-compose")){
    await menu("MailBox");
    await click("New mail");
    await page.getByLabel("To",{exact:true}).fill("alice@browser.example");
    page.once("dialog",dialog=>dialog.dismiss());
    await click("Inbox");
    assert.equal(await page.getByLabel("To",{exact:true}).inputValue(),"alice@browser.example");
    page.once("dialog",dialog=>dialog.accept());
    await menu("Dashboard");
    await heading("Dashboard");
    await menu("MailBox");
    await click("New mail");
    await page.getByLabel("To",{exact:true}).fill("alice@browser.example");
    await page.getByLabel("Subject",{exact:true}).fill("Markdown compose check");
    const editor=page.getByRole("textbox",{name:"Markdown body"});
    await editor.click();
    await page.keyboard.type("Plain paragraph");
    for(const alignment of ["right","center","left"]){
      await page.getByRole("button",{name:"Align "+alignment,exact:true}).click();
      const block=editor.locator("[align="+alignment+"]").filter({hasText:"Plain paragraph"});
      assert.equal(await block.evaluate(node=>getComputedStyle(node).textAlign),alignment);
    }
    await page.keyboard.press("Enter");
    await page.keyboard.type("##### Mailbox compose check");
    await editor.locator("h5").waitFor();
    await page.getByRole("button",{name:"Paragraph style"}).click();
    await page.getByRole("menuitemradio",{name:"Heading 2"}).click();
    await editor.locator("h2").waitFor();
    await editor.evaluate(node=>{
      node.focus();
      const range=document.createRange();
      range.selectNodeContents(node.querySelector("h2"));
      const selection=getSelection();
      selection.removeAllRanges();selection.addRange(range);
    });
    await page.getByRole("button",{name:"Underline",exact:true}).click();
    await page.getByRole("button",{name:"Strikethrough",exact:true}).click();
    await page.getByRole("button",{name:"Align center",exact:true}).click();
    assert.match(await editor.innerHTML(),/<u[ >]|text-decoration[^"]*underline/);
    await click("Send");
    await page.getByText("Message submitted",{exact:true}).waitFor();
    const message=page.getByRole("button",{name:/alice@browser.example/});
    await message.waitFor();
    await click("Inbox");
    await message.click();
    await page.frameLocator("iframe").getByRole("heading",{name:"Mailbox compose check"}).waitFor();
    const received=page.frameLocator("iframe");
    assert.match(await received.locator("main").innerHTML(),/<u[ >]/);
    await received.locator("h2[align=center]").waitFor();
    await received.locator("s, del").or(received.locator("strike")).first().waitFor();
    assert.deepEqual(errors,[]);
    return;
  }
  if (process.argv.includes("--admin-preview")) {
    execFileSync("python3",["-c",[
      "import smtplib,sys",
      "with smtplib.SMTP('127.0.0.1',int(sys.argv[1])) as smtp:",
      " for i in range(11): smtp.sendmail('sender@fixture.example','alice@browser.example','Content-Type: text/html\\r\\nReply-To: reply@fixture.example\\r\\nSubject: Preview test\\r\\n\\r\\n<p>Mailbox preview verified.</p>'+('<p>Long message line</p>\\r\\n'*80))"
    ].join("\n"),String(smtpPort)]);
    await menu("MailBox");
    const rows=page.getByRole("button",{name:/alice@browser.example/});
    assert.equal(await page.locator(".pagination").evaluate(el=>getComputedStyle(el).justifyContent),"center");
    await page.getByRole("button",{name:"Next",exact:true}).click();
    await page.locator('span[aria-current="page"]').filter({hasText:"2"}).waitFor();
    await rows.first().waitFor();
    assert.equal(await rows.count(),1);
    await page.getByRole("button",{name:"Previous",exact:true}).click();
    await page.locator('span[aria-current="page"]').filter({hasText:"1"}).waitFor();
    await rows.first().waitFor();
    assert.equal(await rows.count(),10);
    await rows.first().click();
    await page.frameLocator("iframe").getByText("Mailbox preview verified.",{exact:true}).waitFor();
    const reader=page.locator("iframe");
    await page.waitForFunction(()=>document.querySelector("iframe")?.getBoundingClientRect().height>1000);
    assert.equal(await reader.evaluate(node=>node.contentDocument===null),true);
    assert.ok(await reader.contentFrame().locator("html").evaluate(node=>node.scrollHeight<=innerHeight+1));
    await click("Back");
    await rows.first().click();
    await page.frameLocator("iframe").getByText("Mailbox preview verified.",{exact:true}).waitFor();
    for (const theme of ["dark","light"]) {
      await page.evaluate(value=>document.documentElement.dataset.theme=value,theme);
      const paragraph=page.frameLocator("iframe").getByText("Mailbox preview verified.",{exact:true});
      let matches=false;
      for(let attempt=0;attempt<30&&!matches;attempt++){
        matches=await paragraph.evaluate((node,value)=>{
          const red=Number(getComputedStyle(node).color.match(/\d+/)[0]);
          return node.ownerDocument.querySelector('meta[name="color-scheme"]')?.content===value && (value==="dark")===(red>128);
        },theme);
        if(!matches) await new Promise(resolve=>setTimeout(resolve,100));
      }
      assert.ok(matches,"Message text follows "+theme+" theme");
    }
    assert.equal(await page.locator("iframe").evaluate(f=>getComputedStyle(f).borderTopWidth),"0px");
    const reply=page.waitForResponse(r=>r.url().endsWith("/reply-target"));
    await click("Reply");
    assert.deepEqual(await (await reply).json(),{to:["reply@fixture.example"],subject:"Re: Preview test"});
    const quote=page.getByRole("textbox",{name:"Markdown body"}).locator("blockquote");
    await quote.waitFor();
    assert.equal(await quote.evaluate(node=>node.previousElementSibling?.textContent),"------ Reply -----");
    assert.match(await quote.innerText(),/Mailbox preview verified/);
    assert.equal(await page.getByLabel("To",{exact:true}).inputValue(),"reply@fixture.example");
    assert.equal(await page.getByLabel("Subject",{exact:true}).inputValue(),"Re: Preview test");
    page.once("dialog",dialog=>dialog.accept());
    await click("Cancel");
    await click("Delete");
    await rows.first().waitFor();
    await click("Trash");
    await rows.first().click();
    await page.frameLocator("iframe").getByText("Mailbox preview verified.",{exact:true}).waitFor();
    assert.equal(await page.getByRole("button",{name:"Reply",exact:true}).count(),0);
    await click("Restore");
    await page.getByText("This folder is empty.",{exact:true}).waitFor();
    await click("Inbox");
    await rows.first().click();
    await page.frameLocator("iframe").getByText("Mailbox preview verified.",{exact:true}).waitFor();
    await click("Delete");
    await rows.first().waitFor();
    await click("Trash");
    await rows.first().click();
    page.once("dialog",dialog=>dialog.accept());
    await click("Delete");
    await page.getByText("This folder is empty.",{exact:true}).waitFor();
    await menu("Dashboard");
    await heading("Dashboard");
    assert.deepEqual(errors,[]);
    return;
  }
  if (process.argv.includes("--domain-settings")) {
    await menu("Domains");
    await openDomain("browser.example");
    for (const id of ["accounts","limits","admins","aliases","traffic","rules","dns"]) {
      const section = page.locator("#domain-"+id);
      await section.getByRole("heading").first().or(section.getByRole("alert")).first().waitFor();
      assert.equal(await section.getByRole("alert").count(),0, id+" "+await section.innerText()+" "+errors.join(", "));

    }
    const actions = page.locator(".DomainOverview .danger > button");
    const [first, second] = await actions.evaluateAll(buttons => buttons.map(button => {
      const {width, top} = button.getBoundingClientRect();
      return {width, top};
    }));
    assert.equal(first.top, second.top);
    assert.ok(Math.abs(first.width - second.width) < 1);
    const accounts = page.locator("#domain-accounts");
    const controls = await accounts.locator(".AccountRow .tools > button").evaluateAll(buttons =>
      buttons.map(button => { const {top, width} = button.getBoundingClientRect(); return {top,width}; }));
    assert.equal(controls.length, 4);
    assert.equal(controls[0].top, controls[1].top);
    assert.equal(controls[2].top, controls[3].top);
    assert.ok(controls[2].top > controls[0].top);
    assert.ok(controls.every(control => Math.abs(control.width - controls[0].width) < 1));
    await accounts.getByLabel("Mailbox name").fill("second");
    await accounts.getByLabel("Password", {exact:true}).fill("second local passphrase");
    await accounts.getByRole("button",{name:"Create mail account"}).click();
    await accounts.getByText("second@browser.example", {exact:true}).waitFor();
    assert.deepEqual(errors, []);
    return;
  }
  if (measureSetup) {
    const accountSeconds = seconds();
    await click("Sign out");
    await page.getByLabel("Username", {exact:true}).fill("alice@browser.example");
    await page.getByLabel("Password", {exact:true}).fill("browser user passphrase");
    await click("Sign in");
    await heading("Inbox");
    await click("Compose");
    await page.getByLabel("To", {exact:true}).fill("alice@browser.example");
    await page.getByLabel("Subject", {exact:true}).fill("First local delivery");
    await page.getByLabel("Markdown body", {exact:true}).fill("Verified local mailbox delivery.");
    await click("Send");
    await page.getByText("Message submitted", {exact:true}).waitFor();
    await click("Mailbox");
    await page.getByRole("navigation", {name:"Mailbox"}).getByRole("button", {name:/^Inbox/}).click();
    await page.getByRole("button", {name:/First local delivery/}).click();
    await page.locator(".body").filter({hasText:/^\s*Verified local mailbox delivery\.\s*$/}).waitFor();
    const deliverySeconds = seconds();
    assert.deepEqual(errors, []);
    console.log(JSON.stringify({
      platform: process.platform, arch: process.arch, browser: browser.version(),
      binary_sha256: createHash("sha256").update(readFileSync(server)).digest("hex"),
      wizard_seconds: wizardSeconds, account_seconds: accountSeconds, delivery_seconds: deliverySeconds,
    }));
    return;
  }
  await click("Create mail account");
  await page.getByLabel("Mailbox name",{exact:true}).fill("overflow");
  await page.getByLabel("Password",{exact:true}).fill("second mailbox passphrase");
  await click("Create mail account");
  await page.getByText("overflow@browser.example",{exact:true}).waitFor();
  const overflowRow=page.getByRole("listitem").filter({hasText:"overflow@browser.example"});
  // Probe recipient acceptance without sending a message or altering mailbox contents.
  function checkRecipient(local, expected) {
    execFileSync(process.platform==="win32"?"python":"python3",["-c",[
      "import smtplib,sys",
      "with smtplib.SMTP('127.0.0.1',int(sys.argv[1]),timeout=5) as client:",
      "    client.ehlo()",
      "    assert client.mail('sender@example.net')[0] == 250",
      "    code, reply = client.rcpt(sys.argv[2]+'@browser.example')",
      "    assert code == int(sys.argv[3]), (code, reply)"
    ].join("\n"),String(smtpPort),local,String(expected)]);
  }
  await click("Create mail account");
  await page.getByLabel("Mailbox name",{exact:true}).fill("removal");
  await page.getByLabel("Password",{exact:true}).fill("temporary mailbox passphrase");
  await click("Create mail account");
  const removalAddress = "removal@browser.example";
  const removalRow = page.getByRole("listitem").filter({hasText:removalAddress});
  const removeAccount = removalRow.getByRole("button",{name:"Delete account"});
  await Promise.all([page.waitForEvent("dialog").then(dialog=>dialog.dismiss()), removeAccount.click()]);
  checkRecipient("removal",250);
  await Promise.all([page.waitForEvent("dialog").then(dialog=>dialog.accept("wrong address")), removeAccount.click()]);
  checkRecipient("removal",250);
  await Promise.all([page.waitForEvent("dialog").then(dialog=>dialog.accept(removalAddress)), removeAccount.click()]);
  await removalRow.waitFor({state:"detached"});
  checkRecipient("removal",550);
  page.once("dialog",dialog=>dialog.dismiss());
  await overflowRow.getByRole("button",{name:"Disable account"}).click();
  checkRecipient("overflow",250);
  page.once("dialog",dialog=>dialog.accept());
  await overflowRow.getByRole("button",{name:"Disable account"}).click();
  await overflowRow.getByRole("button",{name:"Enable account"}).waitFor();
  checkRecipient("overflow",550);
  checkRecipient("alice",250);
  await domainList();
  const removalDomain = "removal.example";
  await click("Add domain");
  await page.getByLabel("Domain name").fill(removalDomain);
  await click("Add domain");
  await heading("Create mail account");
  await page.getByLabel("Mailbox name",{exact:true}).fill("temporary");
  await page.getByLabel("Password",{exact:true}).fill("temporary domain passphrase");
  await click("Create mail account");
  await page.getByText("temporary@removal.example",{exact:true}).waitFor();
  await click("Back");
  await heading("Domain status");
  const removalCard = page.getByRole("region",{name:removalDomain,exact:true});
  const removeDomain = page.getByRole("button",{name:"Delete domain"});
  await removeDomain.click();
  const deletion=page.getByRole("dialog",{name:"Delete domain"});
  await deletion.getByRole("button",{name:"Cancel"}).click();
  await page.getByText("Mail accounts · 1",{exact:true}).waitFor();
  await page.evaluate(async name => {
    const response = await fetch("/api/domains");
    const domain = (await response.json()).items.find(item => item.name === name);
    const added = await fetch("/api/domains/" + domain.id + "/accounts", {
      method:"POST", headers:{"Content-Type":"application/json","X-RMail-Request":"1"},
      body:JSON.stringify({local:"concurrent",password:"separate mailbox passphrase"}),
    });
    if (added.status !== 201) throw Error("Concurrent account creation failed");
  }, removalDomain);
  await removeDomain.click();
  await deletion.getByLabel("Domain name").fill(removalDomain);
  await deletion.getByRole("button",{name:"Delete domain"}).click();
  await page.getByRole("alert").filter({hasText:"The domain’s accounts have changed."}).waitFor();
  await page.reload();
  await openDomain(removalDomain);
  await page.getByText("Mail accounts · 2",{exact:true}).waitFor();
  await removeDomain.click();
  await deletion.getByLabel("Domain name").fill(removalDomain);
  await deletion.getByRole("button",{name:"Delete domain"}).click();
  await heading("Domains");
  await removalCard.waitFor({state:"detached"});
  await page.reload();
  await heading("Domains");
  assert.equal(await removalCard.count(),0);
  await openDomain("browser.example");
  page.once("dialog",dialog=>dialog.accept());
  await click("Disable domain");
  await page.getByRole("button",{name:"Enable domain"}).waitFor();
  checkRecipient("alice",550);
  await click("DNS configuration");
  await page.getByText("This domain is disabled. Its accounts cannot sign in or receive new mail.").waitFor();
  await click("Back");
  await click("Mail accounts");
  await page.getByText("This domain is disabled. Its accounts cannot sign in or receive new mail.").waitFor();
  await click("Back");
  await click("Enable domain");
  await page.getByRole("button",{name:"Disable domain"}).waitFor();
  checkRecipient("alice",250);
  checkRecipient("overflow",550);
  await click("Mail accounts");
  await overflowRow.getByRole("button",{name:"Enable account"}).click();
  await overflowRow.getByRole("button",{name:"Disable account"}).waitFor();
  checkRecipient("overflow",250);
  await overflowRow.getByRole("button",{name:"Reset password"}).click();
  await overflowRow.getByLabel("New password",{exact:true}).fill("browser reset passphrase");
  await overflowRow.getByLabel("Confirm new password",{exact:true}).fill("mistyped passphrase");
  await overflowRow.getByRole("button",{name:"Reset password"}).click();
  await page.getByRole("alert").filter({hasText:"The new passwords do not match."}).waitFor();
  await overflowRow.getByLabel("Confirm new password",{exact:true}).fill("browser reset passphrase");
  await overflowRow.getByRole("button",{name:"Reset password"}).click();
  await overflowRow.getByRole("status").filter({hasText:"Password reset for overflow@browser.example."}).waitFor();
  await overflowRow.getByRole("button",{name:"Account limits"}).click();
  await page.getByLabel("Storage limit",{exact:true}).fill("0.0000001");
  assert.equal(await page.getByRole("button",{name:"Save limits"}).isDisabled(),true);
  await click("Storage unit");
  await page.getByRole("menuitemradio",{name:"B",exact:true}).click();
  await page.getByLabel("Storage limit",{exact:true}).fill("1");
  await page.getByLabel("Daily recipient limit",{exact:true}).fill("3");
  await click("Save limits");
  await page.getByText("Limits saved.",{exact:true}).waitFor();
  execFileSync(process.platform==="win32"?"python":"python3",["-c",[
    "import smtplib,sys",
    "with smtplib.SMTP('127.0.0.1',int(sys.argv[1]),timeout=5) as client:",
    "    try: client.sendmail('sender@example.net','overflow@browser.example','Subject: Quota\\r\\n\\r\\nLimit test')",
    "    except smtplib.SMTPDataError as exc: assert exc.smtp_code==452",
    "    else: raise AssertionError('Storage limit was not enforced')"
  ].join("\n"),String(smtpPort)]);
  await click("Back");
  await overflowRow.getByRole("button",{name:"Account limits"}).click();
  assert.equal(await page.getByLabel("Storage limit",{exact:true}).inputValue(),"1");
  assert.equal(await page.getByLabel("Daily recipient limit",{exact:true}).inputValue(),"3");
  await click("Back");
  const accountList = /\/api\/domains\/\d+\/accounts$/;
  await page.route(accountList,route=>route.continue({url:route.request().url()+"?limit=1"}));
  await click("Back");
  await click("Domain mail traffic");
  const domainTraffic = page.getByRole("region", {name:"Mail traffic over the last 7 days"});
  await domainTraffic.getByRole("columnheader",{name:"Received",exact:true}).waitFor();
  await domainTraffic.getByRole("columnheader",{name:"External forwards queued"}).waitFor();
  const monthlyUsage = page.getByRole("region",{name:"Monthly external forwards queued"});
  await monthlyUsage.waitFor();
  assert.match(await monthlyUsage.innerText(), /0\s*·\s*Partial month/);
  await click("Refresh");
  await click("Back");
  await click("Sender rules");
  const domainThreshold = page.getByRole("button", {name:"Content spam threshold"});
  assert.match(await domainThreshold.innerText(), /Use server default/);
  await domainThreshold.click();
  await page.getByRole("menuitemradio", {name:"3", exact:true}).click();
  await page.getByRole("region",{name:"Content check"}).getByRole("button",{name:"Save",exact:true}).click();
  await page.getByText("Threshold saved.", {exact:true}).waitFor();
  await click("Add rule");
  await page.getByLabel("Sender address or domain").fill("News.Example");
  await click("Save rule");
  await page.getByText("Rule saved.",{exact:true}).waitFor();
  await click("Back");
  await click("Sender rules");
  await page.getByText("news.example",{exact:true}).waitFor();
  assert.match(await domainThreshold.innerText(), /3/);
  await domainThreshold.click();
  await page.getByRole("menuitemradio", {name:"Use server default", exact:true}).click();
  await page.getByRole("region",{name:"Content check"}).getByRole("button",{name:"Save",exact:true}).click();
  await page.getByText("Threshold saved.", {exact:true}).waitFor();
  page.once("dialog", dialog=>dialog.accept());
  await click("Remove rule");
  await page.getByText("No sender rules.",{exact:true}).waitFor();
  await click("Back");
  await click("Domain administrators");
  await page.getByLabel("Primary email address").fill("overflow@browser.example");
  await click("Grant access");
  await page.getByText("Domain access granted.",{exact:true}).waitFor();
  const delegated = await browser.newPage({locale:"en-US"});
  await delegated.goto(new URL("/",page.url()).href);
  await delegated.getByLabel("Username",{exact:true}).fill("overflow@browser.example");
  await delegated.getByLabel("Password",{exact:true}).fill("browser reset passphrase");
  await delegated.getByRole("button",{name:"Sign in",exact:true}).click();
  await delegated.getByRole("heading",{name:"Domains",exact:true}).waitFor();
  await delegated.getByRole("button",{name:"browser.example",exact:true}).click();
  await delegated.getByRole("heading",{name:"Domain status",exact:true}).waitFor();
  assert.equal(await delegated.getByRole("button",{name:"Disable domain"}).count(),0);
  await delegated.getByText("Domain ownership · Not yet verified", {exact:true}).waitFor();
  await delegated.getByRole("region",{name:"Domain status"}).getByText("Mail hostname not configured", {exact:true}).waitFor();
  await delegated.getByText("Mail accounts · 2", {exact:true}).waitFor();
  const emptyStorage = await delegated.evaluate(() =>
    (0).toLocaleString(document.documentElement.lang) + " Byte");
  await delegated.getByText("Mailbox storage used · "+emptyStorage, {exact:true}).waitFor();
  await delegated.getByRole("button",{name:"Mail accounts",exact:true}).click();
  const managedAccount=delegated.getByRole("listitem").filter({hasText:"alice@browser.example"});
  delegated.once("dialog",dialog=>dialog.accept());
  await managedAccount.getByRole("button",{name:"Disable account"}).click();
  await managedAccount.getByRole("button",{name:"Enable account"}).waitFor();
  checkRecipient("alice",550);
  await managedAccount.getByRole("button",{name:"Enable account"}).click();
  await managedAccount.getByRole("button",{name:"Disable account"}).waitFor();
  checkRecipient("alice",250);
  await delegated.close();

  await page.getByText("overflow@browser.example",{exact:true}).waitFor();
  page.once("dialog",dialog=>dialog.accept());
  await click("Revoke access");
  await page.getByText("Domain access revoked.",{exact:true}).waitFor();
  await page.getByText("No domain administrators assigned.",{exact:true}).waitFor();
  await click("Back");
  await click("Domain limits");
  await page.getByLabel("Storage limit",{exact:true}).fill("1.5");
  await click("Save limits");
  await page.getByText("Limits saved.",{exact:true}).waitFor();
  await click("Back");
  await click("Domain limits");
  assert.equal(await page.getByLabel("Storage limit",{exact:true}).inputValue(),"1.5");
  await page.getByLabel("Storage limit",{exact:true}).fill("0");
  await click("Save limits");
  await page.getByText("Limits saved.",{exact:true}).waitFor();
  await click("Back");
  await click("Account");
  await page.getByText("This browser",{exact:false}).waitFor();
  await click("Back");
  await click("Email aliases");
  await page.getByText("This domain has no email aliases.",{exact:true}).waitFor();
  await page.getByLabel("Alias name",{exact:true}).fill("Help+Desk");
  await click("Destination mailbox");
  await page.getByRole("menuitemradio",{name:"alice@browser.example",exact:true}).click();
  assert.equal(await page.getByLabel("Alias name",{exact:true}).inputValue(),"Help+Desk");
  await click("Add alias");
  await page.getByText("help+desk@browser.example",{exact:true}).waitFor();
  await page.getByLabel("Alias name",{exact:true}).fill("ALICE");
  await click("Add alias");
  await page.getByRole("alert").filter({hasText:"This name is already in use."}).waitFor();
  page.once("dialog",dialog=>dialog.dismiss());
  await click("Remove alias");
  await page.getByText("help+desk@browser.example",{exact:true}).waitFor();
  const catchSettings = page.getByRole("region",{name:"Catch-all address"});
  await catchSettings.getByText("Catch-all is disabled.",{exact:true}).waitFor();
  await catchSettings.getByRole("button",{name:"Load more mailboxes"}).click();
  await click("Catch-all mailbox");
  await page.getByRole("menuitemradio",{name:"overflow@browser.example",exact:true}).click();
  await click("Set destination");
  await catchSettings.getByText("Configured destination · overflow@browser.example",{exact:true}).waitFor();
  await click("Back");
  await click("Email aliases");
  await catchSettings.getByText("Configured destination · overflow@browser.example",{exact:true}).waitFor();
  await page.unroute(accountList);
  await click("Catch-all mailbox");
  await page.getByRole("menuitemradio",{name:"alice@browser.example",exact:true}).click();
  await click("Set destination");
  await catchSettings.getByText("Configured destination · alice@browser.example",{exact:true}).waitFor();
  await menu("Queue");
  await page.getByText("The delivery queue is empty.",{exact:true}).waitFor();
  const sender = await browser.newPage();
  await sender.goto(new URL("/",page.url()).href);
  await sender.evaluate(async()=>{
    async function post(path,data){
      const response = await fetch("/api/"+path,{method:"POST",headers:{"Content-Type":"application/json","X-RMail-Request":"1"},body:JSON.stringify(data)});
      if(!response.ok) throw new Error("Fixture submission failed: "+response.status);
      return response;
    }
    await post("session",{login:"alice@browser.example",password:"browser user passphrase"});
    const to = Array.from({length:26},(_,i)=>"recipient"+i+"@queue.example").join(", ");
    const draft=await (await post("mail/drafts",{to,subject:"Queue browser test",markdown:"Test"})).json();
    await post("mail/drafts/"+draft.id+"/send",{revision:draft.revision});
  });
  await sender.close();
  await click("Refresh");
  await click("Next");
  await heading("Queue");
  await page.getByRole("button",{name:"Previous",exact:true,disabled:false}).waitFor();
  const delivery=page.getByRole("region");
  assert.equal(await delivery.count(),1);
  const recipient=await delivery.getByRole("heading").innerText();
  await click("Previous");
  await page.getByRole("button",{name:"Previous",exact:true,disabled:true}).waitFor();
  assert.equal(await page.getByRole("region").count(),25);
  await click("Next");
  await page.getByRole("button",{name:"Previous",exact:true,disabled:false}).waitFor();
  // 좁은 화면의 행은 요약 카드다. 수신자를 누르면 자세한 내용과 동작이 있는 시트가 열린다.
  const details = page.getByRole("dialog",{name:"Delivery to "+recipient});
  async function openDetails() {
    await delivery.getByRole("button",{name:recipient,exact:true}).click();
    await details.waitFor();
    return details;
  }
  async function closeDetails() {
    await page.keyboard.press("Escape");
    await details.waitFor({state:"detached"});
  }
  const fact = (sheet, term) => sheet.locator("dl > div").filter({has:page.getByText(term,{exact:true})}).locator("dd");
  let deferredEntry;
  async function awaitDeferred(attempts){
    const deadline = Date.now()+30000;
    while (true) {
      const refreshed=page.waitForResponse(response=>response.url().includes("/api/queue?limit="));
      await click("Refresh");
      const {items} = await (await refreshed).json();
      assert.equal(items.length,1);
      assert.equal(items[0].recipient,recipient);
      if (items[0].state==="pending" && items[0].attempts>=attempts && items[0].last_code===421) {
        deferredEntry = items[0];
        break;
      }
      assert.ok(Date.now()<deadline,"Delivery did not defer: "+JSON.stringify(items[0]));
      await new Promise(resolve=>setTimeout(resolve,200));
    }
    assert.equal(deferredEntry.last_temporary_status,"4.3.2");
    assert.ok(deferredEntry.last_attempt_at >= deferredEntry.created && deferredEntry.created > 0);
    const sheet = await openDetails();
    await fact(sheet,"Accepted").waitFor();
    await fact(sheet,"Last attempt started").waitFor();
    await fact(sheet,"Retry deadline").waitFor();
    assert.equal(await fact(sheet,"Reason").innerText(),"The receiving server is temporarily unavailable.");
    assert.equal(await fact(sheet,"Last SMTP reply code").innerText(),"421 4.3.2");
    await closeDetails();
  }
  const firstDelay = page.getByLabel("Initial delay (minutes)");
  await firstDelay.fill("0");
  assert.equal(await page.getByRole("button",{name:"Save retry policy"}).isEnabled(),false);
  await firstDelay.fill("7");
  await click("Save retry policy");
  await page.getByText("Retry policy saved.",{exact:true}).waitFor();
  assert.equal(await firstDelay.inputValue(),"7");
  await page.getByRole("region",{name:"Retry policy"}).getByRole("button",{name:"Cancel",exact:true}).click();
  await awaitDeferred(1);
  await page.getByRole("region",{name:deferredEntry.recipient}).waitFor();
  await (await openDetails()).getByRole("button",{name:"Retry now",exact:true}).click();
  await page.getByText("Delivery scheduled for retry.",{exact:true}).waitFor();
  await awaitDeferred(2);
  page.once("dialog",dialog=>dialog.dismiss());
  await (await openDetails()).getByRole("button",{name:"Cancel",exact:true}).click();
  await details.getByRole("button",{name:"Cancel",exact:true}).waitFor();
  page.once("dialog",dialog=>dialog.accept());
  await details.getByRole("button",{name:"Cancel",exact:true}).click();
  await page.getByText("Delivery cancelled.",{exact:true}).waitFor();
  await details.waitFor({state:"detached"});
  const cancelledSheet = await openDetails();
  assert.equal(await cancelledSheet.getByRole("button",{name:/^(Retry now|Cancel)$/}).count(),0);
  assert.equal(await fact(cancelledSheet,"Retry deadline").count(),0);
  await closeDetails();
  // 상태 탭 이름 뒤에는 건수가 붙는다.
  async function filterQueue(label) {
    const refreshed = page.waitForResponse(r => r.url().includes("/api/queue?limit="));
    await page.getByRole("group",{name:"Delivery status"}).getByRole("button",{name:new RegExp("^"+label+" [0-9,]+$")}).click();
    await refreshed;
  }
  await filterQueue("Failed");
  await page.getByText("No deliveries match these filters.",{exact:true}).waitFor();
  await filterQueue("Cancelled");
  await page.getByRole("region",{name:deferredEntry.recipient}).waitFor();
  assert.equal(await delivery.count(),1);
  await page.getByRole("group",{name:"Delivery status"}).getByRole("button",{name:"Cancelled 1",exact:true}).waitFor();
  assert.equal(await page.getByRole("button",{name:"Previous",exact:true}).isDisabled(),true);
  const recipientField = page.getByLabel("Recipient email address",{exact:true});
  await recipientField.fill("missing@remote.test");
  await recipientField.press("Enter");
  await page.getByText("No deliveries match these filters.",{exact:true}).waitFor();
  await recipientField.fill(deferredEntry.recipient);
  await recipientField.press("Enter");
  await delivery.waitFor();
  await recipientField.fill("");
  await recipientField.press("Enter");
  await filterQueue("All");
  await click("Next");
  await page.getByRole("region",{name:deferredEntry.recipient}).waitFor();
  const queueRoute = "**/api/queue?*";
  for (const [failure_status, last_code, label, failure_notice, noticeLabel, code] of [
    ["5.4.7", 421, "No retry remains within the delivery window.", {state:"deferred",retry_at:1893456000}, "A storage quota prevented delivery of the failure notice.", "421 4.3.2"],
    ["5.1.10", null, "The destination domain does not accept email.", {state:"delivered"}, "Failure notice delivered to the sender’s inbox.", "5.1.10"],
    ["5.2.2", 552, "The destination mailbox is full.", {state:"delivered"}, "Failure notice delivered to the sender’s inbox.", "552 5.2.2"],
    ["5.2.3", 552, "The message exceeds the size limit for this recipient.", {state:"delivered"}, "Failure notice delivered to the sender’s inbox.", "552 5.2.3"],
    ["5.3.4", 552, "The message exceeds the receiving server’s size limit.", {state:"delivered"}, "Failure notice delivered to the sender’s inbox.", "552 5.3.4"],
    ["5.7.1", 550, "The receiving server rejected delivery under its security or authorization policy.", {state:"delivered"}, "Failure notice delivered to the sender’s inbox.", "550 5.7.1"],
    ["5.0.0", 554, "Delivery stopped after a permanent error.", {state:"delivered"}, "Failure notice delivered to the sender’s inbox.", "554"],
  ]) {
    await page.route(queueRoute, async route => {
      await route.fulfill({json:{next:null, items:[{
        ...deferredEntry, state:"failed", failure_status, failure_notice, last_code,
        last_temporary_status: failure_status === "5.4.7" ? deferredEntry.last_temporary_status : undefined,
      }]}});
    });
    await click("Refresh");
    await delivery.getByText("Failed",{exact:true}).waitFor();
    const sheet = await openDetails();
    assert.equal(await fact(sheet,"Reason").innerText(), label);
    assert.equal(await fact(sheet,"Last SMTP reply code").innerText(), code);
    const notice = await fact(sheet,"Failure notice").innerText();
    assert.ok(notice.startsWith(noticeLabel), notice);
    assert.equal(notice.includes("Notice eligible for retry from"), failure_notice.state === "deferred");
    assert.equal(await sheet.getByRole("button", {name:"Cancel"}).count(), 0);
    await closeDetails();
    await page.unroute(queueRoute);
  }
  await click("Domains");
  await page.getByRole("heading",{name:"Domains",exact:true}).waitFor();
  await page.reload();
  await page.getByRole("heading",{name:"Domains",exact:true}).waitFor();
  const overviewRoute = "**/api/statistics/overview";
  await menu("Dashboard");
  await heading("Dashboard");
  if (!remoteMode) {
    await click("Configure automatic certificates");
    await page.getByLabel("Certificate hostnames").fill("localhost");
    assert.equal(await page.getByRole("button",{name:"Request certificate"}).isEnabled(),false);
    await page.getByLabel("I agree to the Let’s Encrypt subscriber agreement.").check();
    await click("Request certificate");
    await page.getByRole("alert").filter({hasText:"Enter a fully qualified mail hostname"}).waitFor();
    await click("Cancel");
  } else {
    await page.getByRole("heading",{name:"System status",exact:true}).waitFor();
    assert.equal(await page.getByRole("button",{name:"Configure automatic certificates"}).count(),0);
  }
  await menu("Spam");
  await heading("Spam rules");
  const threshold = page.getByRole("button", {name:"Content spam threshold"});
  await threshold.click();
  await page.getByRole("menuitemradio", {name:"2", exact:true}).click();
  await page.getByRole("region",{name:"Content check"}).getByRole("button",{name:"Save",exact:true}).click();
  await page.getByText("Threshold saved.", {exact:true}).waitFor();
  await click("Add rule");
  await page.getByLabel("Sender address or domain").fill("global.example");
  await click("Save rule");
  await page.getByText("global.example", {exact:true}).waitFor();
  await click("Back");
  await menu("Spam");
  await page.getByText("global.example", {exact:true}).waitFor();
  assert.match(await threshold.innerText(), /2/);
  page.once("dialog", dialog => dialog.accept());
  await click("Remove rule");
  await page.getByText("No sender rules.", {exact:true}).waitFor();
  await click("Back");
  await page.getByText("Automatic certificate issuance",{exact:true}).locator("..").getByText("Off",{exact:true}).waitFor();
  await menu("Backups");
  await heading("Backups");
  const backups = page.getByRole("region", { name: "Server backup" });
  const backupDownload = page.waitForEvent("download");
  await backups.getByRole("link", {name:"Download encrypted full backup"}).click();
  const encrypted = await backupDownload;
  assert.equal(encrypted.suggestedFilename(), "rmail-backup.tar.age");
  const archive = join(dir, encrypted.suggestedFilename());
  await encrypted.saveAs(archive);
  execFileSync(server, ["restore", archive, "--identity", recoveryKey, "--data-dir", join(dir,"download-restore")]);
  assert.ok(existsSync(join(dir,"download-restore","database","mailserver.db")));
  const fixtureSql = statement => execFileSync(process.platform === "win32" ? "python" : "python3", [
    "-c","import sqlite3,sys\nwith sqlite3.connect(sys.argv[1]) as db: db.execute(sys.argv[2])",
    join(dir,"data","database","mailserver.db"), statement
  ]);
  fixtureSql("CREATE TRIGGER fail_export_audit BEFORE INSERT ON admin_events WHEN NEW.action='encrypted_backup_prepared' BEGIN SELECT RAISE(ABORT,'fixture'); END");
  try {
    const failed = await page.evaluate(async () => {
      const response = await fetch("/api/backups/download?account=alice%40browser.example");
      return [response.status, response.headers.get("content-disposition"), await response.json()];
    });
    assert.deepEqual(failed,[500,null,{error:"storage_error"}]);
  } finally {
    fixtureSql("DROP TRIGGER fail_export_audit");
  }
  const selector = backups.getByLabel("Domain name or primary mailbox address");
  for (const [selection,scope] of [["browser.example","domain"],["alice@browser.example","account"]]) {
    await selector.fill(selection);
    const transfer = page.waitForEvent("download");
    await backups.getByRole("link",{name:"Download encrypted backup for this selection"}).click();
    const file = await transfer;
    assert.equal(file.suggestedFilename(), "rmail-"+scope+".tar.age");
    const path = join(dir,file.suggestedFilename());
    await file.saveAs(path);
    execFileSync(server,["verify-backup",path,"--identity",recoveryKey]);
  }
  await selector.fill("");
  for (const [query,status] of [["account=missing%40browser.example",404],["domain=browser.example&account=",400],["domainz=typo",400]]) {
    assert.equal(await page.evaluate(async q=>(await fetch("/api/backups/download?"+q)).status, query),status);
  }
  await click("Daily backup schedule");
  await backups.getByText(backupRecipient, {exact:true}).waitFor();
  const backupTime = backups.getByLabel("Daily backup time (UTC)");
  const retention = backups.getByLabel("Days to keep daily backups");
  await backupTime.fill("23:59");
  await retention.fill("7");
  await click("Save backup schedule");
  await backups.getByText("Backup schedule saved.").waitFor();
  const runConfig = () => JSON.parse(execFileSync(server, ["--data-dir", join(dir,"data"), "config"]));
  assert.equal(runConfig().daily_backup_at_utc, "23:59");
  await click("Daily backup schedule");
  assert.equal(await backupTime.inputValue(), "23:59");
  assert.equal(await retention.inputValue(), "7");
  await backupTime.fill("");
  await retention.fill("");
  await click("Save backup schedule");
  await backups.getByText("Backup schedule saved.").waitFor();
  assert.equal(runConfig().daily_backup_at_utc, undefined);
  await backups.getByRole("button", { name: "Create full backup" }).click();
  const saved = backups.getByRole("status").locator("code");
  await saved.waitFor();
  const backupPath = await saved.innerText();
  assert.match(backupPath, /^backups\/manual-[0-9a-f-]{36}$/);
  execFileSync(server, ["verify-backup", join(dir, "data", backupPath)]);
  await backups.getByRole("button", {name:"List saved backups"}).click();
  await backups.getByRole("listitem").getByText(backupPath, {exact:true}).waitFor();
  const savedRow = backups.getByRole("listitem").filter({hasText:backupPath});
  await savedRow.getByRole("button", {name:"Verify backup"}).click();
  await savedRow.getByText("Integrity check passed", {exact:true}).waitFor();
  await savedRow.getByRole("button", {name:"Restore to new directory"}).click();
  const restorePath = backupPath.replace("backups/", "restores/");
  await backups.getByText(restorePath, {exact:true}).waitFor();
  execFileSync(server, ["--data-dir", join(dir, "data", restorePath), "doctor"]);
  writeFileSync(join(dir, "data", backupPath, "snapshot-v1.sha256"), "0".repeat(64));
  await savedRow.getByRole("button", {name:"Verify backup"}).click();
  await backups.getByRole("alert").filter({hasText:"Backup verification failed"}).waitFor();
  assert.equal(await savedRow.getByText("Integrity check passed").count(), 0);
  await menu("Dashboard");
  await heading("Dashboard");
  const traffic = page.getByRole("region", {name:"Mail traffic over the last 7 days"});
  const todayCounts = traffic.getByRole("row").last().getByRole("cell");
  await todayCounts.first().waitFor();
  assert.equal(await todayCounts.count(), 3);
  assert.equal((await todayCounts.nth(2).innerText()).trim(), "0");
  assert.ok(Number(await todayCounts.nth(1).innerText()) > 0);
  const sampleTime = page.locator(".overview > .updated:last-child time");
  await sampleTime.waitFor();
  const disk = page.locator(".row").filter({has:page.getByText("Free space on the data volume",{exact:true})}).locator("dd");
  assert.match(await disk.innerText(),/[0-9]/);
  const tls = page.locator(".row").filter({has:page.getByText("Dashboard TLS certificate expiry",{exact:true})}).locator("dd");
  assert.match(await tls.innerText(),/Within validity period.*[0-9]/s);
  const memory = page.locator(".row").filter({has:page.getByText("Server process memory (RSS)",{exact:true})}).locator("dd");
  assert.match(await memory.innerText(),/[1-9]/);
  const lastSuccess = await sampleTime.getAttribute("datetime");
  const queueTotals = page.getByRole("region",{name:"Queue"});
  const cancelled = queueTotals.locator(".row").filter({has:page.getByText("Cancelled",{exact:true})}).locator("dd");
  assert.equal(await cancelled.innerText(),"1");
  await page.route(overviewRoute,route=>route.fulfill({status:503,contentType:"application/json",body:'{"error":"busy"}'}));
  await page.evaluate(()=>document.dispatchEvent(new Event("visibilitychange")));
  await page.getByRole("alert").filter({hasText:"Could not refresh server statistics."}).waitFor();
  assert.equal(await sampleTime.getAttribute("datetime"),lastSuccess);
  assert.equal(await cancelled.innerText(),"1");
  await page.unroute(overviewRoute);
  const recovered = page.waitForResponse(response=>response.url().endsWith("/statistics/overview") && response.ok());
  if(remoteMode) await page.evaluate(()=>document.dispatchEvent(new Event("visibilitychange")));
  const overviewSnapshot = await (await recovered).json();
  await page.getByRole("alert").filter({hasText:"Could not refresh server statistics."}).waitFor({state:"detached"});
  assert.notEqual(await sampleTime.getAttribute("datetime"),lastSuccess);
  await page.route(overviewRoute,async route=>{
    await route.fulfill({json:{...overviewSnapshot, runtime:{
      ...overviewSnapshot.runtime, resident_memory_bytes:null,
    }}});
  });
  await page.evaluate(()=>document.dispatchEvent(new Event("visibilitychange")));
  await memory.filter({hasText:/^Unavailable$/}).waitFor();
  await page.unroute(overviewRoute);
  const renewalRow = page.getByText("Certificate renewal",{exact:true}).locator("..");
  const planned = Math.floor(Date.now()/1000) + 3600;
  for (const [state,label] of [["failed","Daily backup failed. Next attempt"],["schedule_unavailable","Could not read the backup schedule. Next check"]]) {
    await page.route(overviewRoute,route=>route.fulfill({json:{...overviewSnapshot,backup_activity:{
      state, retry_at:planned, last_completed_at:planned-86400,
    }}}));
    await menu("Backups");
    await heading("Backups");
    const retryTime = backups.getByText(label).locator("time");
    await retryTime.waitFor();
    assert.equal(await retryTime.getAttribute("datetime"),new Date(planned*1000).toISOString());
    assert.equal(await backups.getByText("Last daily backup completed during this server run").locator("time").getAttribute("datetime"),new Date((planned-86400)*1000).toISOString());
    await page.unroute(overviewRoute);
    await menu("Dashboard");
    await heading("Dashboard");
  }
  for (const [state,label] of [["scheduled","Scheduled"],["renewing","Renewing"],["issuing","Issuing certificate"],["retry","Failed. Next attempt"]]) {
    const staging = state !== "retry";
    const renewal = ["issuing","renewing"].includes(state) ? {state} : {state,at:planned};
    await page.route(overviewRoute,route=>route.fulfill({json:{...overviewSnapshot,acme:{
      staging,hostnames:["mail.browser.example","smtp.browser.example"],http_challenge_address:staging?"127.0.0.1:8080":null,renewal
    }}}));
    await page.evaluate(()=>document.dispatchEvent(new Event("visibilitychange")));
    await renewalRow.getByText(label,{exact:state==="renewing"}).waitFor();
    await page.getByText(staging ? "Let’s Encrypt staging" : "Let’s Encrypt production",{exact:true}).waitFor();
    await page.getByText("mail.browser.example, smtp.browser.example",{exact:true}).waitFor();
    if (!staging) await page.getByText("DNS-01 via local program",{exact:true}).waitFor();
    if (["issuing","renewing"].includes(state)) assert.equal(await renewalRow.locator("time").count(),0);
    else assert.equal(await renewalRow.locator("time").getAttribute("datetime"),new Date(planned*1000).toISOString());
    await page.unroute(overviewRoute);
  }
  await menu("Logs");
  await heading("Audit log");
  assert.equal(await page.getByLabel("Administrator or target").count(), 0);
  const actionBox = await page.getByRole("button", {name:"Action", exact:true}).boundingBox();
  const searchBox = await page.getByRole("button", {name:"Search", exact:true}).boundingBox();
  assert.ok(actionBox && searchBox && searchBox.x >= actionBox.x + actionBox.width &&
    Math.abs(actionBox.y - searchBox.y) < 2);
  for (const [label,target,actor] of [
    ["Granted domain administrator access","overflow@browser.example → browser.example","root"],
    ["Revoked domain administrator access","overflow@browser.example → browser.example","root"],
    ["Disabled account","alice@browser.example","overflow@browser.example"],
  ]) {
    await click("Action");
    await page.getByRole("menuitemradio",{name:label,exact:true}).click();
    await click("Search");
    await page.getByText(actor + " · " + label + " · " + target,{exact:true}).first().waitFor();
  }
  const auditedChanges = [
    {label:"Changed account limits",action:"account_limits_changed",target:"overflow@browser.example"},
    {label:"Changed domain limits",action:"domain_limits_changed",target:"browser.example"},
    {label:"Deleted account",action:"account_deleted",target:removalAddress},
    {label:"Deleted domain",action:"domain_deleted",target:removalDomain},
  ];
  for (const {label,target} of auditedChanges) {
    await click("Action");
    await page.getByRole("menuitemradio",{name:label,exact:true}).click();
    await click("Search");
    await page.getByText("root · " + label + " · " + target,{exact:true}).first().waitFor();
  }
  for (const label of ["Requested delivery retry","Cancelled delivery"]) {
    await click("Action");
    await page.getByRole("menuitemradio",{name:label,exact:true}).click();
    await click("Search");
    const event = page.getByRole("listitem").filter({has:page.getByText(label,{exact:true})}).filter({hasText:String(deferredEntry.id)}).first();
    await event.waitFor();
    assert.ok((await event.locator("span").innerText()).endsWith(" · "+deferredEntry.id));
  }
  await click("Action");
  await page.getByRole("menuitemradio",{name:"Prepared encrypted backup",exact:true}).click();
  await click("Search");
  const exports = page.getByRole("listitem").filter({has:page.getByText("Prepared encrypted backup",{exact:true})});
  await exports.nth(2).waitFor();
  assert.equal(await exports.count(),3);
  for (const scope of ["server","domain/browser.example","account/alice@browser.example"]) {
    assert.ok((await exports.allTextContents()).some(text=>text.includes("root · Prepared encrypted backup · "+scope)));
  }
  const backupName = backupPath.slice("backups/".length);
  await click("Action");
  await page.getByRole("menuitemradio", {name:"Requested backup verification", exact:true}).click();
  await click("Search");
  const verificationEvents = page.getByRole("listitem").filter({hasText:backupName}).filter({hasText:"Requested backup verification"});
  await verificationEvents.nth(1).waitFor();
  assert.equal(await verificationEvents.count(), 2);
  const [auditDownload] = await Promise.all([
    page.waitForEvent("download"), page.getByRole("button",{name:"Download full audit log"}).click(),
  ]);
  assert.equal(auditDownload.suggestedFilename(),"rmail-audit.ndjson");
  const auditRows = readFileSync(await auditDownload.path(),"utf8").trimEnd().split("\n").map(line=>JSON.parse(line));
  for (const {action,target} of auditedChanges) {
    assert.ok(auditRows.some(row=>row.action===action && row.subject===target && row.actor==="root"));
  }
  await menu("Dashboard");
  await heading("Dashboard");
  await menu("Domains");
  await openDomain("browser.example");
  const planRoute = "**/api/domains/*/dns";
  const observed = Math.floor(Date.now()/1000);
  let gate = {permitted:false,checked_at:observed,recheck:{state:"unscheduled"}};
  const initialPlan = page.waitForResponse(response=>response.request().method()==="GET" && /\/api\/domains\/\d+\/dns$/.test(response.url()));
  await click("DNS configuration");
  const realPlan = await (await initialPlan).json();
  await heading("DNS configuration");
  await click("Back");
  await page.route(planRoute, route=>route.fulfill({json:{...realPlan,forwarding_ownership:gate}}));
  await click("DNS configuration");
  const proofPanel = page.getByRole("region",{name:"Domain ownership"});
  await proofPanel.getByText(/^External forwarding blocked by domain policy/).waitFor();
  await proofPanel.getByText("No automatic ownership check scheduled",{exact:true}).waitFor();
  gate = {permitted:true,checked_at:observed,recheck:{state:"scheduled",at:observed+3600}};
  await proofPanel.getByRole("button",{name:"Refresh",exact:true}).click();
  await proofPanel.getByText(/^Domain ownership permits external forwarding/).waitFor();
  const nextProofCheck = proofPanel.getByText(/^Next automatic ownership check/).locator("time");
  assert.equal(await nextProofCheck.getAttribute("datetime"),new Date((observed+3600)*1000).toISOString());
  await page.unroute(planRoute);
  const inbound = page.getByRole("region", {name:"Inbound SMTP"});
  assert.equal(await inbound.locator("p").first().innerText(), "Listening on port " + smtpPort + " · This server only");
  await inbound.getByText("Internet reachability has not been verified.", {exact:true}).waitFor();
  await inbound.getByText("Internet mail servers connect to the MX host on TCP port 25. For direct delivery to this listener, incoming connections on port 25 must reach port " + smtpPort + ".", {exact:true}).waitFor();
  for (const [kind, owner, value] of [
    ["SPF", "browser.example.", "v=spf1 include:existing.example -all"],
    ["DMARC", "_dmarc.browser.example.", "v=DMARC1; p=reject"],
  ]) {
    const route = "**/dns/" + kind.toLowerCase();
    await page.route(route, request => request.fulfill({json:{state:"published", owner, values:[value], suggestion:null}}));
    await click("Check " + kind);
    const panel = page.getByRole("region",{name:kind + " policy"});
    await panel.getByText(value,{exact:true}).waitFor();
    assert.equal(await panel.getByRole("button",{name:"Copy value"}).count(),0);
    await page.unroute(route);
  }
  const mxRoute = "**/api/domains/*/dns/mx";
  await page.route(mxRoute, route => route.fulfill({json:{state:"published",records:[[10,"inbound.example."],[20,"backup.example."]]}}));
  await click("Show published MX records");
  await inbound.getByRole("row", {name:"10 inbound.example.",exact:true}).waitFor();
  await inbound.getByRole("row", {name:"20 backup.example.",exact:true}).waitFor();
  await inbound.getByText("Senders first try connecting to inbound.example.",{exact:true}).waitFor();
  await page.unroute(mxRoute);
  const imapStatus = page.getByRole("region", {name:"Incoming mail (IMAP)"});
  await imapStatus.getByText(remoteMode ? "Listening on port " + imapsPort + " · Implicit TLS · This server only" : "Listener disabled", {exact:true}).waitFor();
  await page.getByRole("region", {name:"Outgoing mail (SMTP)"}).getByText("Listener disabled", {exact:true}).waitFor();
  await click("Test SMTP relay connection");
  await page.getByText("SMTP relay connection failed. Check the server log for details.",{exact:true}).waitFor();
  await click("Show verification record");
  const ownership = page.getByRole("region", {name:"Domain ownership"});
  await ownership.getByText("_rmail-verify.browser.example.", {exact:true}).waitFor();
  await ownership.getByText(/^rmail-verification=[0-9a-f]{32}$/).waitFor();
  const ownershipValue = await ownership.getByText(/^rmail-verification=/).innerText();
  await ownership.getByText("_rmail-verify", {exact:true}).waitFor();
  await click("Verify ownership");
  await ownership.getByRole("status").waitFor();
  const detectRoute = /\/api\/system\/public-addresses$/;
  await page.route(detectRoute, route => {
    assert.equal(route.request().method(), "POST");
    return route.fulfill({json:{ipv4:null, ipv6:"2606:4700:4700::1111"}});
  });
  const v6Field = page.getByLabel("Public IPv6 address (optional)");
  await click("Check public addresses");
  await page.getByText("Could not determine the public IPv4 address. You can enter it manually.").waitFor();
  assert.equal(await v6Field.inputValue(), "");
  await click("Use 2606:4700:4700::1111");
  assert.equal(await v6Field.inputValue(), "2606:4700:4700::1111");
  await page.unroute(detectRoute);
  await page.getByLabel("Mail server hostname").fill("mail.browser.example");
  await page.getByLabel("Public IPv4 address (optional)").fill("192.168.1.1");
  await click("Save and generate records");
  await page.getByText("Enter a public IPv4 address for the mail host.", {exact:true}).waitFor();
  await page.getByLabel("Public IPv4 address (optional)").fill("8.8.8.8");
  await page.getByLabel("Public IPv6 address (optional)").fill("2606:4700:4700::1111");
  await click("Save and generate records");
  const mailTls = page.getByRole("region", {name:"Mail server TLS certificate"});
  await mailTls.getByText(remoteMode ? "mail.browser.example · Hostname missing from certificate" : "No mail listener is using TLS.", {exact:true}).waitFor();
  await page.getByRole("heading",{name:"MX · Not checked"}).waitFor();
  assert.equal(await page.getByRole("heading",{name:/^AAAA ·/}).count(),0);
  const guides = page.getByRole("region", {name:"DNS provider"});
  for (const [name, content, host] of [
    ["Cloudflare", "DNS only", "developers.cloudflare.com"],
    ["GoDaddy", "Add New Record", "www.godaddy.com"],
    ["Namecheap", "Custom MX", "www.namecheap.com"],
    ["AWS Route 53", "Leave Record name empty", "docs.aws.amazon.com"],
    ["Google Cloud DNS", "Add standard", "docs.cloud.google.com"],
    ["Porkbun", "leave Host empty", "kb.porkbun.com"],
    ["Gabia", "DNS Management", "customer.gabia.com"],
  ]) {
    await guides.getByRole("button", {name:"DNS provider"}).click();
    await guides.getByRole("menuitemradio", {name, exact:true}).click();
    await guides.getByText(content, {exact:false}).waitFor();
    assert.equal(new URL(await guides.getByRole("link").getAttribute("href")).hostname, host);
  }
  const guideDownload = page.waitForEvent("download");
  await page.getByRole("link", {name:"Download setup guide"}).click();
  const guideFile = await guideDownload;
  assert.equal(guideFile.suggestedFilename(), "browser.example-dns.txt");
  const guideText = readFileSync(await guideFile.path(), "utf8");
  for (const value of ["mail.browser.example.", "8.8.8.8", "Priority · 10", "v=DKIM1;", "customer.gabia.com", "_rmail-verify.browser.example.", ownershipValue])
    assert.ok(guideText.includes(value), value);
  for (const value of ["Published MX records", "Priority 10 · inbound.example.", "Priority 20 · backup.example.",
      "Senders first try connecting to inbound.example.", "Observed TXT value · v=spf1 include:existing.example -all", "Observed TXT value · v=DMARC1; p=reject"])
    assert.ok(guideText.includes(value), value);
  assert.ok(!guideText.includes("2606:4700:4700::1111"));
  await guides.getByRole("button", {name:"DNS provider"}).click();
  await guides.getByRole("menuitemradio", {name:"Other DNS provider"}).click();
  await guides.getByText(/copy the relative host/).waitFor();
  assert.equal(await guides.getByRole("link").count(), 0);
  const mx = page.locator("section.record").filter({has:page.getByRole("heading",{name:/^MX ·/})});
  await page.context().grantPermissions(["clipboard-read","clipboard-write"],{origin:new URL(page.url()).origin});
  await mx.getByRole("button",{name:"Copy value",exact:true}).click();
  assert.equal(await page.evaluate(()=>navigator.clipboard.readText()),"mail.browser.example.");
  await mx.getByRole("button",{name:"Copy host",exact:true}).click();
  assert.equal(await page.evaluate(()=>navigator.clipboard.readText()),"@");
  await guides.getByRole("button",{name:"DNS provider"}).click();
  await guides.getByRole("menuitemradio",{name:"AWS Route 53",exact:true}).click();
  await mx.getByText("Leave empty",{exact:true}).waitFor();
  assert.equal(await mx.getByRole("button",{name:"Copy host"}).count(),0);
  await mx.getByRole("button",{name:"Copy value"}).click();
  assert.equal(await page.evaluate(()=>navigator.clipboard.readText()),"10 mail.browser.example.");
  const dkimRecord = page.locator("section.record").filter({has:page.getByRole("heading",{name:/^TXT ·/})});
  await dkimRecord.getByRole("button",{name:"Copy value"}).click();
  const awsDkim = await page.evaluate(()=>navigator.clipboard.readText());
  assert.match(awsDkim, /^"v=DKIM1; [^"]{1,247}"(?: "[^"]{1,255}")*$/);
  assert.ok(guideText.includes(awsDkim.slice(1,-1).replaceAll('" "',"")));
  const awsGuideDownload = page.waitForEvent("download");
  await page.getByRole("link",{name:"Download setup guide"}).click();
  const awsGuide = readFileSync(await (await awsGuideDownload).path(),"utf8");
  assert.ok(awsGuide.includes("Value · " + awsDkim));
  assert.ok(awsGuide.includes("10 mail.browser.example."));
  await click("Copy all records");
  assert.ok((await page.evaluate(()=>navigator.clipboard.readText())).includes(awsDkim));
  await guides.getByRole("button",{name:"DNS provider"}).click();
  await guides.getByRole("menuitemradio",{name:"Other DNS provider"}).click();
  const download = page.waitForEvent("download");
  await page.getByRole("link",{name:"Export zone file"}).click();
  const zone = readFileSync(await (await download).path(), "utf8");
  for (const existing of ["inbound.example.", "existing.example", "p=reject"]) assert.ok(!zone.includes(existing));
  assert.match(zone, /@ IN MX 10 mail\.browser\.example\./);
  assert.ok(zone.includes('_rmail-verify IN TXT "' + ownershipValue + '"'));
  const ttl = /^\$TTL (\d+)$/m.exec(zone)[1];
  await mx.getByText("Suggested TTL (seconds) " + ttl, {exact:true}).waitFor();
  assert.ok(guideText.includes("Suggested TTL (seconds) · " + ttl));
  const check = page.waitForResponse(r=>r.url().endsWith("/dns/verify"));
  await click("Verify DNS");
  const result=await (await check).json();
  await page.getByText("DNS records verified: " + result.filter(r => r.status === "verified").length + " / " + result.length, {exact:true}).waitFor();
  assert.ok(Number.isInteger(result[0].checked_at) && result[0].checked_at > 0);
  const lastCheck = await page.getByText(/^Last DNS check · /).innerText();
  await click("Back");
  await click("DNS configuration");
  await page.getByText(lastCheck, {exact:true}).waitFor();
  const labels={verified:"Verified",warning:"Check routing",missing:"Record missing",invalid:"Value mismatch",unreachable:"Lookup unavailable",unsupported:"Unsupported check"};
  const checkedGuideDownload = page.waitForEvent("download");
  await page.getByRole("link",{name:"Download setup guide"}).click();
  const checkedGuide = readFileSync(await (await checkedGuideDownload).path(),"utf8").split("\n\n");
  for (const {record,status} of result) {
    const section = checkedGuide.find(text => text.startsWith(record.kind + "\n") && text.includes(" · " + record.fqdn + "\n"));
    assert.ok(section?.includes("\n" + labels[status] + "\n" + lastCheck), record.fqdn);
    await page.getByRole("heading",{name:record.kind+" · "+labels[status],exact:true}).waitFor();
  }
  const dnsVerifyRoute = "**/api/domains/*/dns/verify";
  await page.route(dnsVerifyRoute, route => route.fulfill({json: result.map(({record, checked_at}) => {
    if (record.kind === "MX") return {record, checked_at, status:"invalid", conflict:"null_mx"};
    if (record.kind === "TXT") return {record, checked_at, status:"invalid", conflict:"multiple_txt"};
    return {record, checked_at, status:"unreachable"};
  })}));
  await click("Verify DNS");
  await page.getByText("DNS records verified: 0 / " + result.length, {exact:true}).waitFor();
  await mx.getByText(/published MX record points to a single dot/).waitFor();
  await page.getByText(/resolver found multiple TXT records/).waitFor();
  await page.getByText(/Check the server’s DNS resolver/).waitFor();
  await page.unroute(dnsVerifyRoute);
  await page.route(dnsVerifyRoute, route => route.fulfill({json: result.map(({record, checked_at}) =>
    record.kind === "MX" ? {record, checked_at, status:"warning", conflict:"preferred_mx"} : {record, checked_at, status:"verified"}
  )}));
  await click("Verify DNS");
  await mx.getByRole("heading", {name:"MX · Check routing"}).waitFor();
  await mx.getByText(/Another MX host has higher priority/).waitFor();
  await page.getByText("DNS records verified: " + (result.length - 1) + " / " + result.length, {exact:true}).waitFor();
  await page.unroute(dnsVerifyRoute);
  await page.clock.install();
  const automatic = page.getByRole("checkbox", {name:"Recheck while this page is visible until all records match"});
  let autoCalls = 0;
  await page.route(dnsVerifyRoute, route => {
    autoCalls++;
    return route.fulfill({json: result.map(({record, checked_at}) => ({
      record, checked_at, status: autoCalls < 3 ? "missing" : "verified",
    }))});
  });
  const waitForCheck = () => page.waitForResponse(r => r.url().endsWith("/dns/verify"));
  const firstAuto = waitForCheck();
  await automatic.check();
  await firstAuto;
  await page.getByRole("heading", {name:"MX · Record missing"}).waitFor();
  const secondAuto = waitForCheck();
  await page.clock.fastForward(30000);
  await secondAuto;
  await page.getByRole("heading", {name:"MX · Record missing"}).waitFor();
  await page.clock.fastForward(30000);
  assert.equal(autoCalls, 2);
  const finalAuto = waitForCheck();
  await page.clock.fastForward(30000);
  await finalAuto;
  await page.getByRole("heading", {name:"MX · Verified"}).waitFor();
  assert.equal(await automatic.isChecked(), false);
  await page.clock.fastForward(900000);
  assert.equal(autoCalls, 3);
  await page.unroute(dnsVerifyRoute);
  const spfPanel = page.getByRole("region",{name:"SPF policy"});
  await spfPanel.getByText(/This domain sends through an SMTP relay/).waitFor();
  assert.equal(await spfPanel.getByRole("checkbox").count(), 0);
  const inspected = page.waitForResponse(r=>r.url().endsWith("/dns/spf"));
  await click("Check SPF");
  const spfResponse = await inspected;
  assert.deepEqual(spfResponse.request().postDataJSON().direct_senders, []);
  const outcome = await spfResponse.json();
  await spfPanel.getByText(outcome.owner,{exact:true}).waitFor();
  assert.equal(outcome.suggestion, null);
  assert.equal(await spfPanel.getByRole("button",{name:"Copy value"}).count(), 0);
  const policyCheck=page.waitForResponse(r=>r.url().endsWith("/dns/dmarc"));
  await click("Check DMARC");
  const policyResult=await (await policyCheck).json();
  const policyPanel=page.getByRole("region",{name:"DMARC policy"});
  await policyPanel.getByText(policyResult.owner,{exact:true}).waitFor();
  assert.equal(await policyPanel.getByRole("button",{name:"Copy value"}).count(),policyResult.state==="missing"?1:0);
  await click("Copy all records");
  const copiedPolicies = await page.evaluate(()=>navigator.clipboard.readText());
  if (policyResult.suggestion) assert.ok(copiedPolicies.includes(policyResult.owner + "\t\t" + policyResult.suggestion));
  else assert.ok(!copiedPolicies.includes("v=DMARC1;"));
  // Exercise the download and both retry messages independently of public DNS.
  const dmarcRoute = /\/dns\/dmarc$/;
  const zoneRoute = /\/dns\/zone$/;
  const approved = "v=DMARC1; p=none";
  await page.route(dmarcRoute,route => route.fulfill({json:{
    owner:"_dmarc.browser.example.",state:"missing",values:[],suggestion:approved
  }}));
  await click("Check DMARC");
  await policyPanel.getByRole("button",{name:"Copy value"}).waitFor();
  const testZone = zone + '_dmarc IN TXT "v=DMARC1; p=none"\n';
  for (const [status,code] of [[409,"zone_policy_changed"],[503,"zone_lookup_failed"],[200,""]]) {
    await page.route(zoneRoute,async route => {
      assert.equal(route.request().method(),"POST");
      assert.deepEqual(route.request().postDataJSON(),{spf:null,dmarc:approved});
      await route.fulfill({status,json:status === 200 ? testZone : {error:code}});
    });
    const downloading = status === 200 ? page.waitForEvent("download") : null;
    await click("Export zone file");
    if (downloading) {
      const saved = await downloading;
      assert.equal(saved.suggestedFilename(),"mail.zone");
      assert.equal(readFileSync(await saved.path(),"utf8"),testZone);
    } else {
      await page.getByText(status === 409 ? /The DNS policy or sending configuration changed/ : /DNS lookup failed. Retry the zone export/).waitFor();
    }
    await page.unroute(zoneRoute);
  }
  await page.unroute(dmarcRoute);
  const reverse = page.getByRole("region",{name:"Reverse DNS",exact:true});
  await reverse.getByRole("cell",{name:"Not checked",exact:true}).first().waitFor();
  const checkedReverse = page.waitForResponse(r=>r.url().endsWith("/dns/reverse"));
  await click("Check reverse DNS");
  const checks = await (await checkedReverse).json();
  assert.equal(checks.length,1);
  const [addressCheck]=checks;
  assert.equal(addressCheck.hostname,"mail.browser.example");
  assert.equal(addressCheck.address,"8.8.8.8");
  await reverse.getByRole("row").filter({has:page.getByRole("cell")}).getByRole("cell",{name:labels[addressCheck.ptr],exact:true}).first().waitFor();
  await reverse.getByRole("cell",{name:labels[addressCheck.forward_confirmation]??"Skipped",exact:true}).last().waitFor();
  await page.getByLabel("Public IPv4 address (optional)").fill("");
  await click("Save and generate records");
  await reverse.waitFor({state:"detached"});
  assert.equal(await page.getByText(/^Last DNS check · /).count(), 0);
  await click("Back");
  await page.getByText("Mail server hostname · mail.browser.example", {exact:true}).waitFor();
  await click("DNS configuration");
  assert.equal(await page.getByLabel("Mail server hostname").inputValue(),"mail.browser.example");
  await click("Back");
  await click("Mail accounts");
  await click("Language");
  await page.getByRole("menuitemradio", { name: "한국어" }).click();
  await heading("메일 계정");
  await click("로그아웃");
  await heading("Sign in");
  await stop();
  await page.goto(await start(remoteMode));
  await heading("Sign in");
  await page.getByLabel("Username", { exact: true }).fill("root");
  await page.getByLabel("Password", { exact: true }).fill("wrong passphrase");
  await click("Sign in");
  await page
    .getByRole("alert")
    .filter({ hasText: "Check your username and password." })
    .waitFor();
  await page.getByLabel("Username", { exact: true }).fill("root");
  await page
    .getByLabel("Password", { exact: true })
    .fill("browser setup passphrase");
  await click("Sign in");
  await heading("대시보드");
  await menu("도메인");
  await heading("도메인");
  await page.getByRole("button", { name: "browser.example", exact: true }).click();
  await heading("도메인 상태");
  await click("이메일 별칭");
  await page.getByText("help+desk@browser.example",{exact:true}).waitFor();
  execFileSync(process.platform === "win32" ? "python" : "python3", ["-c",
    ["import smtplib,sys","from email.message import EmailMessage",
     "m=EmailMessage(); m['From']='Example Sender <sender@author.test>'; m['To']='help+desk@browser.example'; m['Subject']='Browser mailbox test'; m['DKIM-Signature']='v=1; d=author.test'",
     "m.set_content('Message delivered over SMTP.'); m.add_alternative('<table><tr><td>Formatted receipt</td></tr></table><a href=https://mail-image.invalid/private-token><b>https://</b>receipts.example</a><img src=https://mail-image.invalid/pixel><script>document.body.append(9384721)</script>',subtype='html'); m.add_attachment(bytes(range(256))*4096,maintype='application',subtype='octet-stream',filename='자료.bin')",
     "with smtplib.SMTP('127.0.0.1',int(sys.argv[1]),timeout=5) as c: c.send_message(m)"].join("\n"), String(smtpPort)]);
  await page.getByText("설정된 수신 계정 · alice@browser.example",{exact:true}).waitFor();
  execFileSync(process.platform==="win32"?"python":"python3",["-c",[
    "import smtplib,sys",
    "with smtplib.SMTP('127.0.0.1',int(sys.argv[1]),timeout=5) as c:",
    "    assert not c.sendmail('sender@author.test','unregistered@browser.example','From: sender@author.test\\r\\nSubject: Catch-all delivery test\\r\\n\\r\\nCatch-all body\\r\\n')"
  ].join("\n"),String(smtpPort)]);
  await click("Catch-All 끄기");
  await page.getByText("Catch-All이 꺼져 있습니다.",{exact:true}).waitFor();
  page.once("dialog",dialog=>dialog.accept());
  await click("별칭 해제");
  await page.getByText("이 도메인에 등록된 이메일 별칭이 없습니다.",{exact:true}).waitFor();
  execFileSync(process.platform==="win32"?"python":"python3",["-c",[
    "import smtplib,sys",
    "with smtplib.SMTP('127.0.0.1',int(sys.argv[1]),timeout=5) as c:",
    "    c.ehlo(); assert c.mail('sender@author.test')[0]==250",
    "    assert c.rcpt('unregistered@browser.example')[0]==550",
    "    assert c.rcpt('help+desk@browser.example')[0]==550",
    "    assert c.rcpt('alice@browser.example')[0]==250"
  ].join("\n"),String(smtpPort)]);
  await page.getByLabel("별칭 이름",{exact:true}).fill("outgoing");
  await click("대상 메일함");
  await page.getByRole("menuitemradio",{name:"alice@browser.example",exact:true}).click();
  await click("별칭 추가");
  await page.getByText("outgoing@browser.example",{exact:true}).waitFor();
  await click("뒤로");
  await click("메일 계정");
  await page.getByText("alice@browser.example", { exact: true }).waitFor();
  await click("로그아웃");
  await page.getByLabel("Username", {exact:true}).fill("alice@browser.example");
  await page.getByLabel("Password", {exact:true}).fill("browser user passphrase");
  await click("Sign in");
  await heading("Inbox");
  assert.equal(await page.evaluate(async () => (await fetch("/api/backups/download")).status), 403);
  const searchField = page.getByLabel("Search messages in this folder");
  await click("Filters");
  await page.getByLabel("Sender name or address").fill("EXAMPLE SENDER");
  await page.getByLabel("Recipient name or address").fill("HELP+DESK");
  await click("Search");
  await page.getByRole("button",{name:/Browser mailbox test/}).waitFor();
  await page.getByLabel("Recipient name or address").fill("sender@author.test");
  await click("Search");
  await page.getByText("No matching messages.",{exact:true}).waitFor();
  await click("Clear search");
  await page.getByLabel("Received from").fill("2100-01-01");
  await page.getByLabel("Received through").fill("2000-12-31");
  await click("Search");
  await page.getByText("The end date must be on or after the start date.").waitFor();
  await page.getByLabel("Received through").fill("");
  await click("Search");
  await page.getByText("No matching messages.",{exact:true}).waitFor();
  await click("Clear search");
  await click("Reply status");
  await page.getByRole("menuitemradio",{name:"Answered",exact:true}).click();
  await click("Search");
  await page.getByText("No matching messages.",{exact:true}).waitFor();
  await click("Reply status");
  await page.getByRole("menuitemradio",{name:"Unanswered",exact:true}).click();
  await click("Search");
  await page.getByRole("button",{name:/Browser mailbox test/}).waitFor();
  await click("Clear search");
  await click("Star status");
  await page.getByRole("menuitemradio",{name:"Starred",exact:true}).click();
  await click("Search");
  await page.getByText("No matching messages.",{exact:true}).waitFor();
  await click("Clear search");
  await click("Filters");
  await searchField.fill("자료");
  await click("Search");
  await page.getByRole("button",{name:/Browser mailbox test/}).waitFor();
  await page.getByRole("button",{name:/Catch-all delivery test/}).waitFor({state:"hidden"});
  await searchField.fill("unmatched literal");
  await searchField.press("Enter");
  await page.getByText("No matching messages.",{exact:true}).waitFor();
  await searchField.fill("");
  await click("Filters");
  await click("Read status");
  await page.getByRole("menuitemradio",{name:"Unread",exact:true}).click();
  await click("Search");
  await page.getByRole("button",{name:/Catch-all delivery test/}).click();
  await page.getByText("Catch-all body",{exact:true}).waitFor();
  await page.getByText("DKIM signatures", {exact:true}).click();
  await page.getByText("No DKIM signature", {exact:true}).waitFor();
  await page.getByText("DMARC author check", {exact:true}).click();
  await page.locator("details").filter({has:page.getByText("DMARC author check",{exact:true})}).getByText(/author.test/).waitFor();
  await page.getByText("SPF sender check", {exact:true}).click();
  await page.getByText("Envelope sender domain · author.test", {exact:true}).waitFor();
  await click("Back");
  await page.getByRole("button",{name:/Catch-all delivery test/}).waitFor({state:"hidden"});
  await click("Clear search");
  await page.getByRole("button",{name:/Browser mailbox test/}).click();
  await page.getByText("Message delivered over SMTP.",{exact:true}).waitFor();
  const signature = page.locator("details").filter({has:page.getByText("DKIM signatures", {exact:true})});
  if (!await signature.evaluate(element => element.open)) await signature.locator("summary").click();
  await signature.getByText("Invalid signature or key", {exact:true}).waitFor();
  const warning = page.getByRole("region",{name:"Link text and destination differ"});
  await warning.getByText("receipts.example",{exact:true}).waitFor();
  await warning.getByText("mail-image.invalid",{exact:true}).waitFor();
  assert.equal(await warning.getByRole("link").count(),0);
  assert.doesNotMatch(await warning.innerText(),/private-token/);
  await click("View formatted message");
  const formattedFrame = page.locator('iframe[title="Formatted message"]');
  assert.equal(await formattedFrame.getAttribute("sandbox"),"allow-scripts");
  await formattedFrame.contentFrame().getByRole("cell",{name:"Formatted receipt"}).waitFor();
  assert.equal(await formattedFrame.contentFrame().locator("img[src],script:not([src='/assets/mail-frame-size.js']):not([src$='/assets/mail-frame-size.js']),a[href]").count(),0);
  assert.doesNotMatch(await formattedFrame.contentFrame().locator("body").innerText(),/9384721/);
  assert.equal(await formattedFrame.evaluate(frame => frame.contentDocument === null),true);
  assert.deepEqual(mailResourceRequests,[]);
  const loaded = page.waitForResponse(r => r.url().endsWith("/image-view"));
  await click("Show images for this message");
  assert.equal((await loaded).status(),200);
  await formattedFrame.contentFrame().locator("img[src]").waitFor({state:"attached"});
  await formattedFrame.contentFrame().locator("img").evaluate(img => img.decode());
  assert.deepEqual(mailResourceRequests,["https://mail-image.invalid/pixel"]);
  assert.equal(await formattedFrame.evaluate(frame => frame.contentDocument === null),true);
  await click("Hide external images");
  await formattedFrame.contentFrame().getByRole("cell",{name:"Formatted receipt"}).waitFor();
  assert.equal(await formattedFrame.contentFrame().locator("img[src]").count(),0);
  await click("Show images for this message");
  await formattedFrame.contentFrame().locator("img[src]").evaluate(img => img.decode());
  const requestsBeforeReopen = mailResourceRequests.length;
  await click("View as text");
  await page.getByText("Message delivered over SMTP.",{exact:true}).waitFor();
  const partDownload = page.waitForEvent("download");
  await page.getByRole("link",{name:"자료.bin"}).click();
  const downloadedPart = await partDownload;
  assert.equal(downloadedPart.suggestedFilename(),"자료.bin");
  const bytePattern = Buffer.from(Array.from({length:256},(_,i)=>i));
  assert.deepEqual(readFileSync(await downloadedPart.path()),Buffer.alloc(1024*1024,bytePattern));
  await click("Reply");
  await page.getByRole("button",{name:"From",exact:true}).filter({hasText:"alice@browser.example"}).waitFor();
  assert.equal(await page.getByLabel("To",{exact:true}).inputValue(),"sender@author.test");
  assert.equal(await page.getByLabel("Subject",{exact:true}).inputValue(),"Re: Browser mailbox test");
  assert.match(await page.getByLabel("Markdown body",{exact:true}).inputValue(),/> Message delivered over SMTP/);
  page.once("dialog", dialog=>dialog.accept());
  await click("Discard draft");
  await page.getByRole("button",{name:/Browser mailbox test/}).click();
  await click("View formatted message");
  await page.getByRole("button",{name:"Show images for this message"}).waitFor();
  await formattedFrame.contentFrame().getByRole("cell",{name:"Formatted receipt"}).waitFor();
  assert.equal(await formattedFrame.contentFrame().locator("img[src]").count(),0);
  assert.equal(mailResourceRequests.length,requestsBeforeReopen);
  await click("View as text");
  await click("Star message");
  await click("Mark unread");
  await click("Back");
  await page.getByRole("button",{name:/Browser mailbox test.*Unread.*Starred/}).waitFor();
  await page.setViewportSize({width:1280,height:800});
  await click("Personal sender rules");
  await heading("Personal sender rules");
  const personalThreshold = page.getByRole("button", {name:"Content spam threshold"});
  assert.match(await personalThreshold.innerText(), /Use domain default/);
  await personalThreshold.click();
  await page.getByRole("menuitemradio", {name:"3",exact:true}).click();
  await page.getByRole("region",{name:"Content check"}).getByRole("button",{name:"Save",exact:true}).click();
  await page.getByText("Threshold saved.", {exact:true}).waitFor();
  await click("Add rule");
  await page.getByLabel("Sender address or domain").fill("personal.example");
  await click("Save rule");
  await page.getByText("Rule saved.", {exact:true}).waitFor();
  await click("Back");
  await click("Personal sender rules");
  await page.getByText("personal.example", {exact:true}).waitFor();
  assert.match(await personalThreshold.innerText(), /3/);
  await personalThreshold.click();
  await page.getByRole("menuitemradio", {name:"Use domain default",exact:true}).click();
  await page.getByRole("region",{name:"Content check"}).getByRole("button",{name:"Save",exact:true}).click();
  await page.getByText("Threshold saved.", {exact:true}).waitFor();
  await click("Back");
  const navigation = page.getByRole("navigation",{name:"Mailbox"});
  await navigation.waitFor();
  const destinationRoute = "**/api/mail/forward-destination";
  await page.route(destinationRoute, route => route.fulfill({json:{
    domain_verification_required:true, enabled:false, verified:"confirmed@forward.example",
    pending:"replacement@forward.example", expires_at:Math.floor(Date.now()/1000)+600,
  }}));
  await click("Mail client settings");
  await page.getByText("A domain administrator must verify ownership in DNS configuration before external forwarding can be used.",{exact:true}).waitFor();
  await page.getByLabel("External email address").fill("new@forward.example");
  await page.getByLabel("Confirmation code").fill("0".repeat(64));
  for (const name of ["Enable forwarding","Confirm destination","Send confirmation code"]) {
    assert.equal(await page.getByRole("button",{name,exact:true}).isDisabled(),true);
  }
  assert.equal(await page.getByRole("button",{name:"Cancel confirmation request",exact:true}).isEnabled(),true);
  await click("Back");
  await page.unroute(destinationRoute);
  await click("Mail client settings");
  await heading("Mail client settings");
  await heading("Mailbox storage");
  await page.getByText("Storage limit · Unlimited", {exact:true}).waitFor();
  await page.getByLabel("External email address").fill("destination@forward.example");
  await click("Send confirmation code");
  await page.getByText(/Awaiting confirmation.*destination@forward.example/).waitFor();
  await page.getByLabel("Confirmation code").fill("0".repeat(64));
  await click("Confirm destination");
  await page.getByRole("alert").waitFor();
  await click("Cancel confirmation request");
  await page.getByLabel("Confirmation code").waitFor({state:"detached"});
  await page.getByText("Listener disabled",{exact:true}).waitFor();
  await page.context().grantPermissions(["clipboard-read","clipboard-write"],{origin:new URL(page.url()).origin});
  await click("Copy settings");
  const clientConfig = await page.evaluate(()=>navigator.clipboard.readText());
  assert.ok(clientConfig.includes("alice@browser.example"));
  assert.ok(clientConfig.includes("Sign in with your full email address and mailbox password."));
  assert.ok(clientConfig.includes("127.0.0.1 · "+imapsPort+" · Implicit TLS"));
  assert.ok(clientConfig.includes("Outgoing mail (SMTP) · Listener disabled"));
  await click("Back");
  await click("Create folder");
  await page.getByLabel("Folder name").fill("Project drafts");
  await click("Create folder");
  await heading("Project drafts");
  await click("Rename folder");
  assert.equal(await page.getByLabel("Folder name").inputValue(),"Project drafts");
  await page.getByLabel("Folder name").fill("Project mail");
  await click("Rename folder");
  await heading("Project mail");
  await navigation.getByRole("button",{name:/^Inbox/}).click();
  await page.getByRole("button",{name:/Browser mailbox test/}).click();
  await click("Report spam");
  await navigation.getByRole("button",{name:/^Spam/}).click();
  await page.getByRole("button",{name:/Browser mailbox test.*Starred/}).click();
  await click("Not spam");
  await page.getByText("This folder is empty.",{exact:true}).waitFor();
  await navigation.getByRole("button",{name:/^Inbox/}).click();
  await page.getByRole("button",{name:/Browser mailbox test.*Starred/}).click();
  await click("Archive message");
  await navigation.getByRole("button",{name:/^Archive/}).click();
  await page.getByRole("button",{name:/Browser mailbox test.*Starred/}).click();
  assert.equal(await page.getByRole("button",{name:"Archive message",exact:true}).count(),0);
  await click("Destination folder");
  await page.getByRole("menuitemradio",{name:"Project mail"}).click();
  await click("Move");
  await page.getByText("This folder is empty.",{exact:true}).waitFor();
  await navigation.getByRole("button",{name:"Project mail"}).click();
  await page.getByRole("button",{name:/Browser mailbox test/}).waitFor();
  page.once("dialog", dialog=>dialog.dismiss());
  await click("Delete folder");
  await heading("Project mail");
  page.once("dialog", dialog=>dialog.accept());
  await click("Delete folder");
  await heading("Inbox");
  assert.equal(await navigation.getByRole("button",{name:"Project mail",exact:true}).count(),0);
  await navigation.getByRole("button",{name:"Trash",exact:true}).click();
  await page.getByRole("button",{name:/Browser mailbox test/}).click();
  assert.equal(await page.getByRole("button",{name:"Move to Trash"}).count(),0);
  execFileSync(process.platform === "win32" ? "python" : "python3", ["-c", [
    "import imaplib,ssl,sys",
    "with imaplib.IMAP4_SSL('127.0.0.1',int(sys.argv[1]),ssl_context=ssl.create_default_context(cafile=sys.argv[2]),timeout=5) as m:",
    "    m.login('alice@browser.example','browser user passphrase')",
    "    assert m.select('Trash',readonly=True)[1] == [b'1']",
    "    assert b'Message delivered over SMTP.' in m.fetch('1','(BODY.PEEK[])')[1][0][1]",
  ].join("\n"),String(imapsPort),identity]);
  await click("Destination folder");
  await page.getByRole("menuitemradio",{name:"Inbox",exact:true}).click();
  await click("Move");
  await page.getByText("This folder is empty.",{exact:true}).waitFor();
  await navigation.getByRole("button",{name:/^Inbox/}).click();
  await page.getByRole("button",{name:/Browser mailbox test/}).waitFor();
  await page.getByRole("button",{name:/Browser mailbox test/}).click();
  await click("Destination folder");
  await page.getByRole("menuitemradio",{name:"Trash",exact:true}).click();
  await click("Copy");
  await navigation.getByRole("button",{name:"Trash",exact:true}).click();
  await page.getByRole("button",{name:/Browser mailbox test/}).click();
  page.once("dialog", dialog=>dialog.dismiss());
  await click("Delete permanently");
  await page.getByText("Message delivered over SMTP.",{exact:true}).waitFor();
  page.once("dialog", dialog=>dialog.accept());
  await click("Delete permanently");
  await page.getByText("This folder is empty.",{exact:true}).waitFor();
  await navigation.getByRole("button",{name:/^Inbox/}).click();
  await page.getByRole("button",{name:/Browser mailbox test/}).waitFor();
  await page.evaluate(()=>document.documentElement.style.fontSize="200%");
  assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=window.innerWidth));
  await page.keyboard.press("Tab");
  await click("Signature");
  await page.getByLabel("Markdown signature").fill("**Support team**");
  await click("Save signature");
  await click("Compose");
  assert.equal(await page.getByLabel("Markdown body",{exact:true}).inputValue(),"\n\n**Support team**");
  await page.getByLabel("To",{exact:true}).fill("alice@browser.example");
  await click("From");
  await page.getByRole("menuitemradio",{name:"outgoing@browser.example",exact:true}).click();
  await page.getByLabel("Subject",{exact:true}).fill("Markdown round trip");
  async function setComposeView(name) {
    await click("Composer view");
    await page.getByRole("menuitemradio",{name,exact:true}).click();
  }
  await setComposeView("Editor only");
  assert.equal(await page.locator("iframe").count(),0);
  const bodyEditor = page.getByLabel("Markdown body",{exact:true});
  const ignoredDuringComposition = await bodyEditor.evaluate(element => {
    const event = new KeyboardEvent("keydown",{bubbles:true,cancelable:true,key:"s",ctrlKey:true,isComposing:true});
    return element.dispatchEvent(event);
  });
  assert.ok(ignoredDuringComposition);
  for (const modifier of ["ctrlKey","metaKey"]) {
    const handled = await bodyEditor.evaluate((element, key) =>
      !element.dispatchEvent(new KeyboardEvent("keydown",{bubbles:true,cancelable:true,key:"s",[key]:true})),
      modifier);
    assert.ok(handled);
  }

  let releaseSave;
  const pausedSave = new Promise(resolve => {releaseSave = resolve});
  let signalStart;
  const startedSave = new Promise(resolve => {signalStart = resolve});
  const draftRoute = /\/api\/mail\/drafts\/\d+$/;
  const writes = [];
  await page.route(draftRoute, async route => {
    if (route.request().method() === "PUT") {
      writes.push(route.request().postDataJSON());
      if (writes.length === 1) {
        signalStart();
        await pausedSave;
      }
    }
    await route.continue();
  });
  await bodyEditor.fill("첫 번째 초안");
  await Promise.race([startedSave, page.waitForTimeout(5000).then(() => {
    throw new Error("Autosave did not start");
  })]);
  await page.getByLabel("Markdown body",{exact:true}).fill("## Hello\n\n**Verified**\n\n**Support team**");
  await bodyEditor.press("Control+s");
  await bodyEditor.press("Meta+s");
  releaseSave();
  await page.getByText("Draft saved",{exact:true}).waitFor();
  assert.equal(writes.length,2);
  assert.equal(writes[1].revision,writes[0].revision + 1);
  assert.equal(writes[1].content.markdown,await bodyEditor.inputValue());
  await page.unroute(draftRoute);
  const textBeforeFailure = await bodyEditor.inputValue();
  let saveAttempts = 0;
  await page.route(draftRoute, async route => {
    if (route.request().method() === "PUT" && ++saveAttempts === 1) {
      await route.abort();
    } else {
      await route.continue();
    }
  });
  await bodyEditor.fill("First unsaved edit");
  await page.getByRole("alert").filter({hasText: "Could not reach the server"}).waitFor();
  await page.waitForTimeout(1400);
  assert.equal(saveAttempts, 1);
  const recoveredSave = page.waitForResponse(response =>
    draftRoute.test(response.url()) && response.ok() && response.request().method() === "PUT" &&
    response.request().postDataJSON().content.markdown === "Recovered edit");
  await bodyEditor.fill("Recovered edit");
  await recoveredSave;
  await page.getByRole("alert").waitFor({state:"detached"});
  assert.equal(saveAttempts, 2);
  await page.unroute(draftRoute);
  await page.route(draftRoute, route => route.fulfill({status:507,json:{error:"storage_full"}}), {times:1});
  const unsaved = "Keep this draft while the server volume is full";
  await bodyEditor.fill(unsaved);
  await page.getByRole("alert").filter({hasText:"The server is out of storage space."}).waitFor();
  assert.equal(await bodyEditor.inputValue(),unsaved);
  const retried = page.waitForResponse(response => draftRoute.test(response.url()) &&
    response.request().method() === "PUT" && response.ok() && response.request().postDataJSON().content.markdown === unsaved);
  await click("Retry saving draft");
  await retried;
  await page.getByRole("alert").waitFor({state:"detached"});
  await bodyEditor.fill(textBeforeFailure);
  const toField = page.getByLabel("To", {exact:true});
  await toField.fill("incomplete-address");
  await click("Send");
  await page.getByText("Check the values you entered.", {exact:true}).waitFor();
  const corrected = page.waitForResponse(response =>
    draftRoute.test(response.url()) && response.ok() && response.request().method() === "PUT" &&
    response.request().postDataJSON().content.to === "alice@browser.example");
  await toField.fill("alice@browser.example");
  await corrected;
  await page.getByText("Draft saved", {exact:true}).waitFor();
  await setComposeView("Preview only");
  assert.equal(await page.getByLabel("Markdown body",{exact:true}).count(),0);
  await page.frameLocator("iframe").locator("strong",{hasText:"Verified"}).waitFor();
  await setComposeView("Split view");
  await page.getByLabel("Markdown body",{exact:true}).waitFor();
  await page.frameLocator("iframe").locator("strong",{hasText:"Verified"}).waitFor();
  await page.getByText("Draft saved",{exact:true}).waitFor();
  await click("Save and close");
  await navigation.getByRole("button",{name:"Drafts",exact:true}).click();
  await click("Markdown round trip");
  assert.equal(await page.getByLabel("Markdown body",{exact:true}).inputValue(),"## Hello\n\n**Verified**\n\n**Support team**");
  await page.getByRole("button",{name:"From",exact:true}).filter({hasText:"outgoing@browser.example"}).waitFor();
  const picker = page.locator('input[type="file"]');
  const sample = {name:"notes.bin",mimeType:"application/octet-stream",buffer:Buffer.from([0,255,13,10])};
  await picker.setInputFiles([sample, {...sample, name:"large.bin", buffer:Buffer.alloc(2 * 1024 * 1024 + 1)}]);
  await page.getByText("This request exceeds the size or item limit.",{exact:true}).waitFor();
  assert.equal(await page.getByText(sample.name,{exact:true}).count(),0);
  const originalBody = await bodyEditor.inputValue();
  const changedBody = originalBody + "\nAutosave after attachment error";
  const autosaved = page.waitForResponse(response =>
    response.request().method() === "PUT" && /\/mail\/drafts\/\d+$/.test(response.url()) &&
    response.request().postDataJSON()?.content?.markdown === changedBody && response.ok());
  await bodyEditor.fill(changedBody);
  await autosaved;
  await bodyEditor.fill(originalBody);
  await picker.setInputFiles(sample);
  await page.getByText(sample.name,{exact:true}).waitFor();
  await click("Language");
  await page.getByRole("menuitemradio", {name:"한국어"}).click();
  assert.equal(await page.getByLabel("Markdown 본문", {exact:true}).inputValue(), originalBody);
  assert.equal(await page.getByLabel("제목", {exact:true}).inputValue(), "Markdown round trip");
  await page.getByText(sample.name, {exact:true}).waitFor();
  await click("언어");
  await page.getByRole("menuitemradio", {name:"English", exact:true}).click();
  assert.equal(await bodyEditor.inputValue(), originalBody);
  await click("Remove attachment");
  await page.getByText(sample.name,{exact:true}).waitFor({state:"detached"});
  await picker.setInputFiles(sample);
  await page.getByText(sample.name,{exact:true}).waitFor();
  await click("Save and close");
  await navigation.getByRole("button",{name:"Drafts",exact:true}).click();
  await click("Markdown round trip");
  await page.getByText(sample.name,{exact:true}).waitFor();
  await click("Send");
  await page.getByText("Message submitted",{exact:true}).waitFor();
  await navigation.getByRole("button",{name:/^Inbox/}).click();
  await page.getByRole("button",{name:/Markdown round trip/}).click();
  const attachmentURL = await page.getByRole("link",{name:sample.name}).getAttribute("href");
  const downloaded = await page.evaluate(async url => Array.from(new Uint8Array(await (await fetch(url)).arrayBuffer())),attachmentURL);
  assert.deepEqual(downloaded,Array.from(sample.buffer));
  await page.locator(".body").filter({hasText:"Verified"}).waitFor();
  await click("Forward with attachments");
  await page.getByText(sample.name,{exact:true}).waitFor();
  assert.equal(await page.getByLabel("To",{exact:true}).inputValue(),"");
  assert.equal(await page.getByLabel("Subject",{exact:true}).inputValue(),"Fwd: Markdown round trip");
  assert.match(await bodyEditor.inputValue(),/Verified/);
  await click("Save and close");
  await navigation.getByRole("button",{name:"Drafts",exact:true}).click();
  await click("Fwd: Markdown round trip");
  await page.getByLabel("To",{exact:true}).fill("alice@browser.example");
  await click("Send");
  await page.getByText("Message submitted",{exact:true}).waitFor();
  await navigation.getByRole("button",{name:/^Inbox/}).click();
  await page.getByRole("button",{name:/Fwd: Markdown round trip/}).click();
  const forwardedURL = await page.getByRole("link",{name:sample.name}).getAttribute("href");
  const forwardedBytes = await page.evaluate(async url => Array.from(new Uint8Array(await (await fetch(url)).arrayBuffer())),forwardedURL);
  assert.deepEqual(forwardedBytes,Array.from(sample.buffer));
  await page.locator(".body").filter({hasText:"Verified"}).waitFor();
  await click("Compose");
  await click("Message format");
  await page.getByRole("menuitemradio",{name:"Plain text",exact:true}).click();
  await page.getByLabel("Subject",{exact:true}).fill("Literal body");
  await page.getByLabel("Plain text body",{exact:true}).fill("**literal**");
  await picker.setInputFiles(sample);
  await page.getByText(sample.name, {exact:true}).waitFor();
  await click("Save and close");
  execFileSync(process.platform === "win32" ? "python" : "python3", ["-c", [
    "import imaplib,ssl,sys",
    "from email.message import EmailMessage",
    "m=EmailMessage(); m['From']='alice@browser.example'; m['Bcc']='private@example.net'; m['Subject']='IMAP draft to edit'; m.set_content('IMAP body')",
    "with imaplib.IMAP4_SSL('127.0.0.1',int(sys.argv[1]),ssl_context=ssl.create_default_context(cafile=sys.argv[2]),timeout=5) as c:",
    "    c.login('alice@browser.example','browser user passphrase')",
    "    assert c.append('Drafts',None,None,m.as_bytes())[0]=='OK'",
  ].join("\n"),String(imapsPort),identity]);
  await navigation.getByRole("button",{name:"Drafts",exact:true}).click();
  await page.getByRole("button",{name:/IMAP draft to edit/}).click();
  await click("Edit a plain-text copy");
  assert.equal(await page.getByLabel("Plain text body",{exact:true}).inputValue().then(v => v.trim()),"IMAP body");
  page.once("dialog", dialog => dialog.accept());
  await click("Discard draft");
  const openedDraft = page.waitForResponse(response =>
    draftRoute.test(response.url()) && response.request().method() === "GET");
  await click("Literal body");
  const draftResponse = await openedDraft;
  const opened = await draftResponse.json();
  assert.equal(await page.getByLabel("Plain text body",{exact:true}).inputValue(),"**literal**");
  assert.equal(await page.locator("iframe").count(),0);
  const downloadLink = page.getByRole("link",{name:"Download draft (.eml)"});
  assert.equal(await downloadLink.getAttribute("href"), `/api/mail/drafts/${opened.id}/original?revision=${opened.revision}`);
  const downloadEvent = page.waitForEvent("download");
  await downloadLink.click();
  const downloadedDraft = await downloadEvent;
  assert.equal(downloadedDraft.suggestedFilename(), "draft.eml");
  assert.equal(await downloadedDraft.failure(), null);
  const secondTab = await page.context().newPage();
  await secondTab.goto(new URL("/",page.url()).href);
  const status = await secondTab.evaluate(async ({url, draft}) => {
    const response = await fetch(url, {method:"PUT", headers:{
      "Content-Type":"application/json", "X-RMail-Request":"1",
    }, body:JSON.stringify({revision:draft.revision, content:{...draft.content, markdown:"Edit from second tab"}})});
    return response.status;
  }, {url:draftResponse.url(), draft:opened});
  assert.equal(status,200);
  await secondTab.close();
  let conflictingWrites = 0;
  const countWrites = request => {
    if (request.url() === draftResponse.url() && request.method() === "PUT") conflictingWrites++;
  };
  page.on("request", countWrites);
  const plainEditor = page.getByLabel("Plain text body", {exact:true});
  await plainEditor.fill("Edit from first tab");
  await page.getByText("This draft changed in another tab. Save a copy to keep your edits.", {exact:true}).waitFor();
  await plainEditor.fill("Recovered first-tab edits");
  await page.getByLabel("Subject",{exact:true}).fill("Recovered copy");
  await page.waitForTimeout(1400);
  assert.equal(conflictingWrites, 1);
  page.off("request", countWrites);
  const copySaved = page.waitForResponse(response =>
    response.url() === draftResponse.url() + "/copy" && response.request().method() === "POST" && response.ok());
  await click("Save a copy");
  const copy = await (await copySaved).json();
  assert.notEqual(copy.id, opened.id);
  assert.deepEqual(copy.attachments.map(a => [a.name,a.bytes]), [[sample.name,sample.buffer.length]]);
  assert.notEqual(copy.attachments[0].id, opened.attachments[0].id);
  assert.equal(copy.content.markdown,"Recovered first-tab edits");
  const persisted = await page.evaluate(async url => (await (await fetch(url)).json()).content.markdown, draftResponse.url());
  assert.equal(persisted, "Edit from second tab");
  await click("Recovered copy");
  await page.getByText(sample.name, {exact:true}).waitFor();
  const removed = await page.evaluate(async draft => {
    const response = await fetch(`/api/mail/drafts/${draft.id}/attachments/${draft.attachments[0].id}`, {
      method:"DELETE", headers:{"Content-Type":"application/json", "X-RMail-Request":"1"},
      body:JSON.stringify({revision:draft.revision}),
    });
    return response.status;
  }, copy);
  assert.equal(removed, 200);
  await plainEditor.fill("Recover after attachment removal");
  await page.getByText("This draft changed in another tab. Save a copy to keep your edits.", {exact:true}).waitFor();
  await click("Save a copy");
  await page.getByText("An attachment was removed from the original draft. You can still save a text-only copy.", {exact:true}).waitFor();
  const textSaved = page.waitForResponse(response =>
    response.url().endsWith("/api/mail/drafts") && response.request().method() === "POST" && response.ok());
  await click("Save a text-only copy");
  const recoveredText = await (await textSaved).json();
  assert.equal(recoveredText.content.markdown, "Recover after attachment removal");
  assert.deepEqual(recoveredText.attachments, []);
  await page.emulateMedia({ colorScheme: "dark" });
  const other = await browser.newPage();
  await other.goto(new URL("/",page.url()).href);
  const otherId = await other.evaluate(async()=>{
    async function signIn(password){
      return fetch("/api/session",{method:"POST",headers:{"Content-Type":"application/json","X-RMail-Request":"1"},body:JSON.stringify({login:"alice@browser.example",password})});
    }
    if ((await signIn("invalid password")).status!==401) throw new Error("Invalid password accepted");
    if (!(await signIn("browser user passphrase")).ok) throw new Error("Second session failed");
    const {items}=await (await fetch("/api/preferences/sessions")).json();
    return items.find(row=>row.current).id;
  });
  await click("Account");
  await heading("Account security");
  const devices = page.getByRole("region",{name:"App passwords"});
  await devices.getByLabel("Device name").fill("Browser test device");
  await devices.getByRole("button",{name:"Generate app password"}).click();
  await devices.locator("code").waitFor();
  assert.match(await devices.locator("code").innerText(), /^rmail-app-[0-9a-f]{64}$/);
  execFileSync(process.platform === "win32" ? "python" : "python3", ["-c", [
    "import imaplib,ssl,sys",
    "with imaplib.IMAP4_SSL('127.0.0.1',int(sys.argv[1]),ssl_context=ssl.create_default_context(cafile=sys.argv[2]),timeout=5) as client:",
    "    client.login('alice@browser.example',sys.stdin.read())",
  ].join("\n"),String(imapsPort),identity],{input:await devices.locator("code").innerText()});
  await devices.getByRole("button",{name:"Done"}).click();
  assert.equal(await devices.locator("code").count(), 0);
  page.once("dialog",dialog=>dialog.accept());
  await devices.getByRole("button",{name:"Revoke password"}).click();
  await devices.getByText("Browser test device",{exact:true}).waitFor({state:"detached"});
  await page.getByRole("region",{name:"Login history"}).getByText("Browser test device",{exact:true}).waitFor();
  await page.getByRole("region",{name:"Login history"}).getByText("Web · Sign-in failed",{exact:true}).first().waitFor();
  const sessionRow=page.getByRole("region",{name:"Active sessions"}).locator(".row").filter({has:page.getByText("Web · #"+otherId,{exact:true})});
  page.once("dialog",dialog=>dialog.dismiss());
  await sessionRow.getByRole("button",{name:"End session"}).click();
  assert.equal(await other.evaluate(async()=>(await fetch("/api/session")).status),200);
  page.once("dialog",dialog=>dialog.accept());
  await sessionRow.getByRole("button",{name:"End session"}).click();
  await page.getByText("Session ended.",{exact:true}).waitFor();
  assert.equal(await other.evaluate(async()=>(await fetch("/api/session")).status),401);
  await other.close();
  await page.getByLabel("Current password",{exact:true}).fill("incorrect");
  await page.getByLabel("New password",{exact:true}).fill("replacement mailbox passphrase");
  await page.getByLabel("Confirm new password",{exact:true}).fill("mismatch");
  await click("Change password");
  await page.getByRole("alert").filter({hasText:"The new passwords do not match."}).waitFor();
  await page.getByLabel("Confirm new password",{exact:true}).fill("replacement mailbox passphrase");
  await click("Change password");
  await page.getByRole("alert").filter({hasText:"The current password is incorrect."}).waitFor();
  await page.getByLabel("Current password",{exact:true}).fill("browser user passphrase");
  await click("Change password");
  await heading("Sign in");
  await page.getByRole("status").filter({hasText:"Password changed. Sign in with your new password."}).waitFor();
  await page.getByLabel("Username",{exact:true}).fill("alice@browser.example");
  await page.getByLabel("Password",{exact:true}).fill("replacement mailbox passphrase");
  await click("Sign in");
  await heading("Inbox");
  await click("Account");
  const factor = page.getByRole("region", {name:"Two-factor authentication"});
  await factor.getByRole("button", {name:"Set up"}).click();
  const setupKey = await factor.locator("code").innerText();
  assert.match(setupKey, /^[A-Z2-7]{32}$/);
  const bits = Array.from(setupKey, c => "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".indexOf(c).toString(2).padStart(5, "0")).join("");
  const key = Buffer.from(bits.match(/.{8}/g).map(byte => parseInt(byte, 2)));
  function totp(step) {
    const data = Buffer.alloc(8);
    data.writeBigUInt64BE(BigInt(step));
    const mac = createHmac("sha1", key).update(data).digest();
    return ((mac.readUInt32BE(mac[19] & 15) & 0x7fffffff) % 1000000).toString().padStart(6, "0");
  }
  await factor.getByLabel("Confirm your account password").fill("replacement mailbox passphrase");
  const enrolledStep = Math.floor(Date.now() / 30000);
  await factor.getByLabel("Authenticator code").fill(totp(enrolledStep));
  await factor.getByRole("button", {name:"Enable two-factor authentication"}).click();
  await factor.getByRole("button", {name:"Turn off"}).waitFor();
  await click("Sign out");
  await heading("Sign in");
  await page.getByLabel("Username",{exact:true}).fill("alice@browser.example");
  await page.getByLabel("Password",{exact:true}).fill("replacement mailbox passphrase");
  await click("Sign in");
  await page.getByLabel("Authenticator code").fill(totp(Math.max(enrolledStep+1, Math.floor(Date.now()/30000))));
  await click("Sign in");
  await heading("Inbox");
  await click("Mail client settings");
  const appAuth = "Use your full email address and an app password for IMAP and SMTP. Create an app password in Account security.";
  await page.getByText(appAuth,{exact:true}).waitFor();
  await click("Copy settings");
  const securedConfig = await page.evaluate(()=>navigator.clipboard.readText());
  assert.ok(securedConfig.includes(appAuth));
  assert.ok(!securedConfig.includes("mailbox password"));
  if (remoteMode) assert.ok(requests.every(url => !url.includes(token)), "Token appeared in an HTTP URL");
  assert.deepEqual(errors, []);
  console.log(
    `Verified ${remoteMode ? "remote" : "local"} browser setup, language switching, login, domain and account creation, restart, SMTP delivery, mailbox preview, flags and folder transfer.`,
  );
}

try {
  await run();
} finally {
  if (browser) await browser.close();
  await stop();
  if (relay.listening) relay.close();
  rmSync(dir, { recursive: true, force: true });
}
