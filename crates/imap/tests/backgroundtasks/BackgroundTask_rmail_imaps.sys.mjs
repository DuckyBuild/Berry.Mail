import { MailServices } from "resource:///modules/MailServices.sys.mjs";

function waitForUrl(start) {
  return new Promise((resolve, reject) => {
    start({
      OnStartRunningUrl() {},
      OnStopRunningUrl(_url, status) {
        if (Components.isSuccessCode(status)) resolve();
        else reject(new Error("IMAP operation failed: " + status.toString(16)));
      },
    });
  });
}

async function until(check, description, timeoutMs = 10000) {
  const {setTimeout} = ChromeUtils.importESModule("resource://gre/modules/Timer.sys.mjs");
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const value = check();
    if (value) return value;
    await new Promise(resolve => setTimeout(resolve, 200));
  }
  throw new Error("Timed out waiting for " + description);
}

async function composeDraft(identity, drafts, marker) {
  const params = Cc["@mozilla.org/messengercompose/composeparams;1"].createInstance(Ci.nsIMsgComposeParams);
  params.identity = identity;
  params.type = Ci.nsIMsgCompType.New;
  params.format = Ci.nsIMsgCompFormat.PlainText;
  params.composeFields = Cc["@mozilla.org/messengercompose/composefields;1"].createInstance(Ci.nsIMsgCompFields);
  params.composeFields.to = identity.email;
  params.composeFields.subject = "초안 " + marker;
  params.composeFields.body = "Original compose body";
  const file = Services.dirsvc.get("ProfD", Ci.nsIFile);
  file.append("compose.bin");
  const attachment = Cc["@mozilla.org/messengercompose/attachment;1"].createInstance(Ci.nsIMsgAttachment);
  attachment.url = Services.io.newFileURI(file).spec;
  attachment.name = "작성자료.bin";
  params.composeFields.addAttachment(attachment);
  identity.draftsFolderURI = drafts.URI;
  // Background tasks skip the main process startup that registers chrome widgets.
  ChromeUtils.importESModule("resource://gre/modules/CustomElementsListener.sys.mjs");
  const setupWidgets = doc => {
    if (doc.URL === "chrome://messenger/content/messengercompose/messengercompose.xhtml") {
      Services.scriptloader.loadSubScript("chrome://messenger/content/customElements.js", doc.documentGlobal);
    }
  };
  Services.obs.addObserver(setupWidgets, "document-element-inserted");
  try {
    const win = Services.ww.openWindow(null, "chrome://messenger/content/messengercompose/messengercompose.xhtml",
      "_blank", "all,chrome,dialog=no,status,toolbar", params);
    await until(() => win.composeEditorReady, "compose editor");
    await win.SaveAsDraft();
    await until(() => win.gMsgCompose.compFields.draftId && !win.gSaveOperationInProgress, "first draft save");
    const first = win.gMsgCompose.compFields.draftId;
    const subject = win.document.getElementById("msgSubject");
    subject.value = "자동 저장 " + marker;
    subject.dispatchEvent(new win.Event("input", {bubbles:true}));
    const editor = win.gMsgCompose.editor.QueryInterface(Ci.nsIEditor);
    editor.selectAll();
    editor.QueryInterface(Ci.nsIEditorMailSupport).insertTextWithQuotations("Updated compose body " + marker);
    await until(() => win.gMsgCompose.compFields.draftId && win.gMsgCompose.compFields.draftId !== first &&
      win.gAutoSaveKickedIn && !win.gSaveOperationInProgress, "one-minute autosave", 80000);
    const uri = win.gMsgCompose.compFields.draftId;
    win.close();

    await waitForUrl(listener => MailServices.imap.selectFolder(drafts, listener, null));
    const messenger = Cc["@mozilla.org/messenger;1"].createInstance(Ci.nsIMessenger);
    const saved = messenger.msgHdrFromURI(uri);
    if (saved.mime2DecodedSubject !== "자동 저장 " + marker) throw new Error("Updated draft list subject differs");
    MailServices.compose.OpenComposeWindow(null, saved, uri, Ci.nsIMsgCompType.Draft,
      Ci.nsIMsgCompFormat.Default, identity, null, null);
    const reopened = await until(() => {
      const current = Services.wm.getMostRecentWindow("msgcompose");
      return current && current !== win && current.composeEditorReady && current;
    }, "reopened draft editor");
    const fields = reopened.gMsgCompose.compFields;
    if (fields.subject !== "자동 저장 " + marker ||
        !reopened.gMsgCompose.editor.document.body.textContent.includes("Updated compose body " + marker) ||
        fields.attachments.length !== 1 || fields.attachments[0].name !== attachment.name) {
      throw new Error("Reopened compose draft differs from autosaved contents");
    }
    reopened.close();
  } finally {
    Services.obs.removeObserver(setupWidgets, "document-element-inserted");
  }
}

export async function runBackgroundTask() {
  const trust = await IOUtils.readUTF8(Services.env.get("RMAIL_TEST_CA"));
  const certDB = Cc["@mozilla.org/security/x509certdb;1"].getService(Ci.nsIX509CertDB);
  certDB.addCertFromBase64(trust.replace(/-----[^-]+-----|\s+/g, ""), "CT,,", "RMail test CA");
  const user = "one@example.org";
  const server = MailServices.accounts.createIncomingServer(user, "localhost", "imap");
  const socketType = Services.env.get("RMAIL_TEST_TLS") === "starttls"
    ? Ci.nsMsgSocketType.alwaysSTARTTLS
    : Ci.nsMsgSocketType.SSL;
  server.port = Number(Services.env.get("RMAIL_TEST_IMAP"));
  server.socketType = socketType;
  server.authMethod = Ci.nsMsgAuthMethod.passwordCleartext;
  const dir = Services.dirsvc.get("ProfD", Ci.nsIFile);
  dir.append("imap-store");
  dir.create(Ci.nsIFile.DIRECTORY_TYPE, 0o700);
  server.localPath = dir;
  Services.prefs.setStringPref("mail.serverDefaultStoreContractID", "@mozilla.org/msgstore/berkeleystore;1");
  server.password = "test-password";
  const account = MailServices.accounts.createAccount();
  account.incomingServer = server;
  const identity = MailServices.accounts.createIdentity();
  identity.email = user;
  account.addIdentity(identity);
  const smtp = MailServices.outgoingServer.createServer("smtp").QueryInterface(Ci.nsISmtpServer);
  smtp.hostname = "localhost";
  smtp.port = Number(Services.env.get("RMAIL_TEST_SUBMISSION"));
  smtp.socketType = socketType;
  smtp.authMethod = Ci.nsMsgAuthMethod.passwordCleartext;
  smtp.username = user;
  identity.smtpServerKey = smtp.key;
  const file = Services.dirsvc.get("ProfD", Ci.nsIFile);
  file.append("submit.eml");
  const id = Services.env.get("RMAIL_TEST_MESSAGE_ID");
  await new Promise((resolve, reject) => {
    smtp.sendMailMessage(file, MailServices.headerParser.parseEncodedHeaderW(user), [], identity,
      user, "test-password", null, false, id, {
        onSendStart() {},
        onSendStop(_url, status) {
          if (Components.isSuccessCode(status)) resolve();
          else reject(new Error("SMTP submission failed: " + status.toString(16)));
        },
      });
  });
  await waitForUrl(listener => MailServices.imap.discoverAllAndSubscribedFolders(server.rootFolder, listener, null));
  const discovered = new Set(server.rootFolder.subFolders.map(folder => folder.name.toLowerCase()));
  for (const name of ["inbox", "sent", "drafts", "archive", "spam", "trash"]) {
    if (!discovered.has(name)) throw new Error("Missing mailbox: " + name);
  }
  const inbox = server.rootFolder.getFolderWithFlags(Ci.nsMsgFolderFlags.Inbox).QueryInterface(Ci.nsIMsgImapMailFolder);
  await waitForUrl(listener => MailServices.imap.selectFolder(inbox, listener, null));
  const header = inbox.msgDatabase.getMsgHdrForMessageID(id);
  if (!header || header.mime2DecodedSubject !== "IMAPS sync · 동기화") throw new Error("Missing delivered header");
  await waitForUrl(listener =>
    MailServices.imap.downloadMessagesForOffline(String(header.messageKey), inbox, listener, null));
  const seenFlag = 0x01;
  await waitForUrl(listener =>
    MailServices.imap.addMessageFlags(inbox, listener, String(header.messageKey), seenFlag, true));
  const archive = server.rootFolder.getChildNamed("Archive");
  const trash = server.rootFolder.getChildNamed("Trash");
  await waitForUrl(listener => MailServices.imap.onlineMessageCopy(
    inbox, String(header.messageKey), archive, true, false, listener, {}, null, null));
  await waitForUrl(listener => MailServices.imap.selectFolder(archive, listener, null));
  const copy = archive.msgDatabase.getMsgHdrForMessageID(id);
  if (!copy) throw new Error("Copied message missing from Archive");
  const filed = server.rootFolder.getChildNamed("받은 자료 & 기록");
  await waitForUrl(listener => MailServices.imap.onlineMessageCopy(
    archive, String(copy.messageKey), filed, true, false, listener, {}, null, null));
  await waitForUrl(listener => MailServices.imap.selectFolder(filed, listener, null));
  if (!filed.msgDatabase.getMsgHdrForMessageID(id)) throw new Error("Missing copy in Korean folder");
  await waitForUrl(listener => MailServices.imap.onlineMessageCopy(
    archive, String(copy.messageKey), trash, true, true, listener, {}, null, null));
  const drafts = server.rootFolder.getChildNamed("Drafts");
  async function saveDraft(filename) {
    const draftFile = Services.dirsvc.get("ProfD", Ci.nsIFile);
    draftFile.append(filename);
    let assignedKey;
    await new Promise((resolve, reject) => {
      MailServices.copy.copyFileMessage(draftFile, drafts, null, true, Ci.nsMsgMessageFlags.Read, "", {
        onStartCopy() {},
        onProgress() {},
        setMessageKey(key) { assignedKey = key; },
        getMessageId() { return null; },
        onStopCopy(status) {
          if (Components.isSuccessCode(status)) resolve();
          else reject(new Error("Draft upload failed: " + status.toString(16)));
        },
      }, null);
    });
    await waitForUrl(listener => MailServices.imap.selectFolder(drafts, listener, null));
    return drafts.msgDatabase.getMsgHdrForKey(assignedKey);
  }
  const original = await saveDraft("draft-first.eml");
  if (!original || original.mime2DecodedSubject !== "작성 중 · Thunderbird") throw new Error("Initial draft missing");
  const revised = await saveDraft("draft.eml");
  if (!revised || revised.mime2DecodedSubject !== "수정한 초안 · Thunderbird") throw new Error("Revised draft missing");
  if (original.messageKey === revised.messageKey || revised.messageId !== "draft-" + id) throw new Error("Draft replacement lost its identity");
  const deletedFlag = 0x08;
  await waitForUrl(listener => MailServices.imap.addMessageFlags(
    drafts, listener, String(original.messageKey), deletedFlag, true));
  await composeDraft(identity, drafts, id);
  return 0;
}
