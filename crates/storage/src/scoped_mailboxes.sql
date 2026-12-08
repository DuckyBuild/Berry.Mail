INSERT INTO main.principals(id,login,verifier,server_admin)
    SELECT id,login,verifier,0 FROM live.principals WHERE id IN (SELECT owner FROM selected_accounts);
INSERT INTO main.accounts SELECT * FROM live.accounts WHERE id IN (SELECT id FROM selected_accounts);
UPDATE main.domains SET used=(SELECT coalesce(sum(used),0) FROM main.accounts);
INSERT INTO main.local_addresses SELECT a.* FROM live.local_addresses a JOIN main.accounts m ON a.account=m.id WHERE a.local<>m.local;
INSERT INTO main.mailboxes SELECT * FROM live.mailboxes WHERE account IN (SELECT id FROM main.accounts);
UPDATE main.sqlite_sequence SET seq=max(seq,(SELECT seq FROM live.sqlite_sequence WHERE name='mailboxes')) WHERE name='mailboxes';
INSERT INTO main.originals SELECT * FROM live.originals WHERE id IN (
    SELECT original FROM live.entries WHERE mailbox IN (SELECT id FROM main.mailboxes)
    UNION SELECT original FROM live.delivery_queue WHERE owner IN (SELECT id FROM main.principals));
INSERT INTO main.entries SELECT * FROM live.entries WHERE mailbox IN (SELECT id FROM main.mailboxes);
INSERT INTO main.delivery_queue SELECT * FROM live.delivery_queue WHERE owner IN (SELECT id FROM main.principals);
INSERT INTO main.queue_temporary_reply SELECT * FROM live.queue_temporary_reply WHERE job IN (SELECT id FROM main.delivery_queue);
INSERT INTO main.forwarded_jobs SELECT * FROM live.forwarded_jobs WHERE job IN (SELECT id FROM main.delivery_queue);
INSERT INTO main.subscriptions SELECT * FROM live.subscriptions WHERE account IN (SELECT id FROM main.accounts);
INSERT INTO main.web_drafts SELECT * FROM live.web_drafts WHERE account IN (SELECT id FROM main.accounts);
INSERT INTO main.draft_attachments SELECT * FROM live.draft_attachments WHERE draft IN (SELECT id FROM main.web_drafts);
INSERT INTO main.draft_senders SELECT * FROM live.draft_senders WHERE draft IN (SELECT id FROM main.web_drafts);
INSERT INTO main.draft_reply_sources SELECT s.* FROM live.draft_reply_sources s JOIN main.entries e USING(mailbox,uid) WHERE s.draft IN (SELECT id FROM main.web_drafts);
INSERT INTO main.account_signatures SELECT * FROM live.account_signatures WHERE account IN (SELECT id FROM main.accounts);
INSERT INTO main.account_content_policy SELECT * FROM live.account_content_policy WHERE account IN (SELECT id FROM main.accounts);
INSERT INTO main.account_sender_rules SELECT * FROM live.account_sender_rules WHERE account IN (SELECT id FROM main.accounts);
INSERT INTO main.forward_destinations(account,verified,requested_at) SELECT account,verified,requested_at FROM live.forward_destinations WHERE account IN (SELECT id FROM main.accounts);
INSERT INTO main.forward_routes SELECT * FROM live.forward_routes WHERE account IN (SELECT id FROM main.accounts);
INSERT INTO main.inbound_dkim SELECT * FROM live.inbound_dkim WHERE original IN (SELECT id FROM main.originals);
INSERT INTO main.inbound_spf SELECT * FROM live.inbound_spf WHERE original IN (SELECT id FROM main.originals);
INSERT INTO main.inbound_dmarc SELECT * FROM live.inbound_dmarc WHERE original IN (SELECT id FROM main.originals);
INSERT INTO main.search_documents SELECT * FROM live.search_documents WHERE original IN (SELECT id FROM main.originals);
INSERT INTO main.search_addresses SELECT * FROM live.search_addresses WHERE original IN (SELECT id FROM main.originals);
INSERT INTO main.ui_preferences SELECT * FROM live.ui_preferences WHERE principal IN (SELECT id FROM main.principals);
INSERT INTO main.two_factor SELECT * FROM live.two_factor WHERE principal IN (SELECT id FROM main.principals);
INSERT INTO main.login_history SELECT * FROM live.login_history WHERE principal IN (SELECT id FROM main.principals);
INSERT INTO main.settings VALUES('scoped_restore_setup','1');
