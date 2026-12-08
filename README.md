# Blueberry Mail

Blueberry Mail is a self-hosted Rust mail server under development. Phase 1 provides the local Mail Core, SQLite storage, authentication, and a single executable. Phase 2 includes SMTP reception for local accounts and aliases, authenticated submission, and queued delivery to recipient MX hosts or a configured TLS SMTP relay. An experimental IMAP listener provides TLS mailbox access. The binary serves a local HTTPS dashboard for administrator setup, sign-in, domain registration and mail account creation. See the [release roadmap](docs/roadmap.md) for their acceptance criteria.

The dashboard and webmail follow your system appearance by default. Use **Appearance** to choose Light or Dark. The selection is saved in this browser and also applies to the sign-in screen.

Search inside a webmail folder by sender, recipient, subject, body text or attachment filename. One- and two-character CJK terms are supported. Use Filters to match a sender or recipient by display name or address. Recipient matches include To, Cc and Bcc headers present in the stored message. You can combine both fields with text, received date, read status, stars, replies, the IMAP draft flag and messages marked for deletion, with or without search text. Sending a webmail reply marks its source message as answered when submission commits. This follows the message if it moves between folders while you are composing. Replies drafted before schema 42 keep their conversation headers but have no saved source entry to mark. The draft filter applies to stored messages with the IMAP draft flag. Markdown compositions appear separately in Drafts. The deletion filter finds messages marked for IMAP expunge. Both dates include the entire selected day in your browser’s time zone. Clear search returns to the whole folder. For large messages, search includes attachment names throughout the MIME structure and reads up to 1 MiB of encoded text body parts. Binary attachments do not consume this text budget. To regenerate it from the stored messages, stop the server and run `mailserver --data-dir ./data rebuild-search`.

Mail users can sign into the dashboard with their email address to browse their folders, read messages, update flags and move or copy messages. Choose **Archive message** to move the selected message to Archive and keep its flags. Blueberry Mail recreates Archive if a mail client removed it. Select a custom folder and choose Rename folder to rename it and its subfolders. Messages keep their IMAP UIDs. Delete folder moves its messages to Trash. Subfolders keep their original paths. Report spam moves the selected message into your Spam folder. Open it there and choose Not spam to return it to Inbox. Both actions preserve flags and are visible in IMAP. Move to Trash keeps the message recoverable. Select it in Trash and move it to the desired folder to restore it. Delete permanently removes the selected Trash entry after confirmation. Attachment downloads include the decoded byte length. For 7bit, 8bit and binary MIME parts the server streams the selected bytes directly from the stored original. Base64 and quoted-printable parts are decoded to a temporary file before download. For originals larger than 1 MiB the preview reads a text body part up to 1 MiB, preferring plain text and converting HTML to display text when needed. For an HTML message, choose View formatted message to see its headings, lists and tables in an isolated frame. This view strips scripts, active links, sender styling and images. View as text returns to the plain preview. The complete original is available as a streamed .eml download. In the mailbox, choose Signature to save a personal Markdown signature for new messages. Compose opens the Markdown editor with autosave and a sandboxed live preview. Choose Attach files or drop files in the attachment area. Each draft can hold up to 16 files, 2 MiB per file and 12 MiB total. Reopening a saved draft restores its attachments. In a received message, choose Forward with attachments to copy its files into a new draft, or Forward text to quote only the body. Forwarding keeps the full available quote when it fits the draft. If Markdown escaping would exceed the draft size limit, the quote uses the first 64 KiB of source text and ends with an ellipsis. Forward with attachments also keeps eligible files when the body exceeds the preview limit, with an ellipsis marking the omitted body. Press Ctrl+S or Command+S to save the draft immediately and keep writing. Use Composer view to switch between the editor, preview, and split view while editing the same draft. Choose Plain text under Message format to send a text/plain body with literal punctuation. Drafts remember the selected format. Reply and Reply all use Reply-To when present and preserve the thread in outgoing message headers. The editor quotes up to 64 KiB of decoded preview text. Messages beyond the preview limit open a reply without a quote. Enter bare addresses separated by commas, reopen saved work from Drafts, and send to local recipients or the outbound queue.

In the dashboard, open Domain administrators for a domain and enter a mail account’s primary address to grant access. Revoking access takes effect on the account’s next request, including in existing sessions.

In **Account security → App passwords**, mailbox users can generate a separate password for each SMTP or IMAP client. Copy it when it appears. Revoking a device password ends its mail sessions and preserves other devices. Changing or resetting the account password, or restoring a backup, revokes all app passwords for the affected accounts.

In **Account security → Two-factor authentication**, enter the setup key into a time-based authenticator app, then confirm with the account password and a fresh six-digit code. Web sign-in prompts for the code after checking your password. Choose **Use an authenticator code** to enter both at once. With two-factor authentication enabled, use an app password for SMTP and IMAP. Changing this setting ends other active sessions. A used code cannot authorize another operation. If you just signed in, wait for the next code before disabling the factor.

For a lost authenticator, the local operator can stop the server and use the offline `reset-password --clear-two-factor` command to replace the password and clear the factor. Ordinary password resets retain the factor. A server backup contains authenticator keys and needs the same access restrictions as the live data directory. Active IMAP and SMTP sessions show the device name assigned to their app password. New successful logins retain that name in the account’s login history after logout or revocation.

When an HTML link displays a web address pointing to another host, webmail shows both domains above the message body. It compares the first 128 KiB of decoded HTML locally and displays up to eight distinct mismatches. The warning contains hostnames only. Received links remain inactive in the formatted view. External images are blocked initially. Select **Show images for this message** to allow the browser to load images with absolute HTTPS addresses in an isolated frame. Image hosts can observe the request. Opening another message resets the choice.

## Inbound sender rules

From Server overview, open **Server sender rules** to set defaults across all hosted domains. The administrator audit log records changes to server and domain rules, including the actor, sender pattern, selected action and affected domain where applicable. Personal rules remain private. Under Domains, choose **Sender rules** to direct incoming SMTP messages to Spam or Inbox. Enter a full envelope sender address or an exact sender domain. Mailbox users can open **Personal sender rules** to set their own exceptions. Each recipient’s matching personal rule takes priority over their domain settings, which in turn override server defaults. Within each list an exact address takes priority over a sender domain. Classification happens before the delivery transaction commits. A domain rule leaves subdomains independent. The SMTP envelope sender is supplied by the sending server and can differ from the visible From header. These rules do not verify sender identity. New domains start with an empty rule list.

Incoming SMTP also checks the first 128 KiB of the wire message for attachments with Windows executable headers and a misleading document or image filename, such as `receipt.pdf` or `photo.jpg.exe`. A matching attachment routes the original message to Spam and suppresses automatic forwarding. Explicit personal, domain and server sender rules take precedence over this attachment check. Failed DMARC with an effective quarantine or reject policy still routes the message to Spam.

Hosted routing operators can start Blueberry Mail with `--require-verified-forwarding-domain`. Before requesting a destination code or enabling external forwarding, a domain administrator must complete the source account domain’s TXT ownership check in **DNS configuration**. The server checks the saved proof again before queuing each forwarded copy, including mail received through an alias. Switching on the policy preserves local delivery and previously queued jobs. Existing routes resume for new messages once the domain is verified. Keep the ownership TXT record published. Hosted mode rechecks previously verified active domains daily. A missing or mismatched record suspends new forwarding immediately after the check. A DNS outage allows forwarding for up to 72 hours after the last successful check. DNS configuration shows whether the domain policy currently allows forwarding, the time of that decision and the next automatic ownership check. Refresh this status to see changes without initiating a DNS lookup. Failed checks retry hourly. A successful automatic or manual check resumes configured routes for subsequent messages. Self-hosted installations use the existing forwarding workflow by default.

In the mailbox, open **Mail client settings** to request a confirmation code at an external forwarding destination. Registering a domain on this server clears confirmed and pending external forwarding addresses in that exact domain. Already accepted queue entries keep their original recipients. Confirmation records mailbox access only. One code is valid for 30 minutes and each account can request one code per minute, subject to its sending limits. Cancel confirmation request invalidates the pending code and preserves the current forwarding route. The currently verified address stays active as a verified destination while a replacement is pending. Choose **Enable forwarding** to forward new messages delivered to this mailbox and retain a local copy. This applies to internet mail, authenticated SMTP submission and webmail. An external address that is also an explicit recipient receives one delivery. Confirming a replacement turns forwarding off until you enable it again. Messages classified as spam, bounces, automated messages and messages previously forwarded by Blueberry Mail stay local. Accepting a new forward consumes one delivery from the forwarding account and domain budgets. If either daily limit is exhausted, inbound SMTP returns a temporary 452 for the whole transaction so the sender can retry. Local copies and outbound queue entries commit together. Retrying an accepted queue entry consumes no additional delivery.

## macOS login service

Place the native binary in a permanent location on the Mac. Install a LaunchAgent as the macOS user who owns the mail data. The following example starts the default loopback HTTPS dashboard.

```sh
mailserver --data-dir ~/BlueberryMail/data service install
mailserver --data-dir ~/BlueberryMail/data service start
mailserver --data-dir ~/BlueberryMail/data status
mailserver --data-dir ~/BlueberryMail/data config
```

Runtime diagnostics go to standard error. The default `--log-level info` includes listener addresses and certificate fingerprints. Use `--log-level warn` for warnings and errors or `--log-level error` for errors only. The running server reports its level and bound addresses through `mailserver config`. This setting applies to diagnostic output independently of stored audit events.

Pass your usual listener, hostname, certificate and relay options to `service install`. The agent stores the executable path, working directory and arguments. Relative configuration paths resolve from that working directory. Launchd starts the agent at subsequent graphical logins and retries abnormal exits. Startup diagnostics go to `logs/service.log` under the data directory.

`service stop` unloads the agent for the current login. `service uninstall` unloads it and removes its registration. Both commands take the same `--data-dir` and preserve stored mail. To change startup options, uninstall and install again. Use `status` and `config` to check whether the server started and which listeners it bound.

## Linux user service

On Linux with a systemd user manager, run the following commands as the mail data owner, from the directory containing the native binary.

```sh
./mailserver --data-dir ~/BlueberryMail/data service install
./mailserver --data-dir ~/BlueberryMail/data service start
./mailserver --data-dir ~/BlueberryMail/data status
```

Installation saves explicit startup options and resolves file paths from the installation directory. The unit starts with the user manager and restarts after an abnormal exit. For unattended operation across logouts, configure lingering for the service user. To view diagnostics, use `journalctl --user -u <unit-name>` with the name printed at installation.

Use the same data directory with `service stop` or `service uninstall`. Uninstall stops and disables the unit and removes its file. Stored mail stays in the data directory. To change startup options, uninstall and install again.

## Windows service

Place the binary in an administrator-managed location such as `C:\Program Files\Blueberry Mail`. In an elevated PowerShell session, create a dedicated data directory. The example below sets the access permissions on this new directory. Each installation uses a virtual service account named after its data directory's service ID.

```powershell
$exe = "$env:ProgramFiles\Blueberry Mail\mailserver.exe"
$data = "$env:ProgramData\Blueberry Mail\data"
New-Item -ItemType Directory -Path $data -Force | Out-Null
$installation = & $exe --data-dir $data service install
if ($LASTEXITCODE -ne 0) { throw "Service installation failed" }
$name = $installation[0] -replace '^Installed ', ''
icacls $data /inheritance:r /grant:r '*S-1-5-32-544:(OI)(CI)F' '*S-1-5-18:(OI)(CI)F' "NT SERVICE\${name}:(OI)(CI)M"
if ($LASTEXITCODE -ne 0) { throw "Could not grant service data access" }
& $exe --data-dir $data service start
& $exe --data-dir $data config
```

For an existing store, preserve its owner and backup permissions and grant the printed service account modify access to the mail data. Grant it read access to any separately configured certificate, private key or relay credential file. Pass listener and TLS options when installing. Windows starts the service at boot. Use `service stop` or `service uninstall` with the same data directory for a graceful shutdown. Uninstall removes the registration and preserves the mail store.

## Back up and restore

With the server running or stopped, create a snapshot in a new directory. Restore into a separate, new data directory and sign in again using the credentials from the backup.

```sh
mailserver --data-dir ./data backup ./snapshot
mailserver verify-backup ./snapshot
mailserver --data-dir ./recovered restore ./snapshot
mailserver --data-dir ./recovered doctor
```

For an encrypted full backup, generate an age X25519 recovery identity once on a trusted machine. Keep the private key file outside the server data directory and retain a separate protected copy. The first command prints the public recipient for the backup server.

```bash
mailserver backup-keygen ./recovery.key
mailserver --data-dir ./data backup ./snapshot.tar.age --recipient age1...
mailserver verify-backup ./snapshot.tar.age --identity ./recovery.key
mailserver --data-dir ./recovered restore ./snapshot.tar.age --identity ./recovery.key
```

Encryption streams a tar archive into a new file. Existing archives and key files are preserved. Creation uses space for a temporary plaintext snapshot under the server backups directory. Verification and restore unpack into a private system temporary directory and verify the snapshot before publishing recovered data. Use private volumes for these locations and the identity, especially on Windows where directory ACLs are inherited. Temporary plaintext can remain after a hard shutdown.

To back up one domain or one primary mailbox address, select the scope on the backup command. The destination can be a snapshot directory or an encrypted archive.

```bash
mailserver backup ./example-snapshot --domain example.com
mailserver backup ./alice.tar.age --account alice@example.com --recipient age1...
mailserver --data-dir ./recovered-alice restore ./alice.tar.age --identity ./recovery.key
```

A scoped restore creates a separate data directory. Open its setup wizard to create a new server administrator. Selected mailboxes retain their login credentials, two-factor enrollment, UIDs, flags, drafts, aliases and sender-owned queue entries. Provisioning the restored server can resume queued deliveries. Domain backups also include domain settings, locally assigned domain administrators, usage history and the domain's DKIM key when configured. Account backups include a minimal parent domain. Server-wide settings, administrator credentials, TLS certificates and other tenants' DKIM keys are excluded. The fresh server uses its default global policies. A server administrator with encrypted downloads enabled can enter the domain or primary mailbox address under **Server backup** to download the same scoped archive.

After restoring, sign in again and request a fresh confirmation code for any pending forwarding destination. Confirmed destinations, enabled forwarding routes and recorded forwarding usage are restored from the snapshot. Resuming an interrupted delivery keeps its original usage count. Snapshots from schema 54 onward also require a forwarding history row for every domain and valid integer days and counts.

Snapshot creation, verification and restore check SQLite table and index integrity and foreign keys. Missing message files are reported by their relative path. A size mismatch includes the expected and actual byte counts. For messages accepted from schema version 47 onward, these operations also compare the original MIME bytes against the SHA-256 digest recorded at ingestion. Earlier messages retain size checks and snapshot checksum protection.

In **Domains → Server overview → Server backup**, select **Create full backup** to save a snapshot under the server data directory. The dashboard shows its relative path after publication. Use that directory with the CLI verify and restore commands. Choose **List saved backups** to browse snapshot directories in the server backup directory, including scheduled snapshots. Listing checks for a snapshot seal. Select **Verify backup** on a listed directory to check its contents, or run `verify-backup` locally. Select **Restore to new directory** to recover a separate server data directory under `restores/<snapshot name>`. An existing destination is preserved. Stop the original server before starting the restored server with `--data-dir` to avoid running both delivery queues. The administrator audit log records backup creation, verification and restore requests from the dashboard, including the administrator and snapshot name. Encrypted dashboard downloads record the administrator and backup scope before streaming starts. This event indicates that the archive was prepared. Manual snapshots are retained until the operator removes them.

In Server overview, open Daily backup schedule to set a UTC time and optional retention in days. Clear both fields to disable the schedule. Changes take effect within one minute when the worker is idle and persist across restarts. An explicit startup schedule takes precedence and appears read-only in the dashboard. To schedule a full online snapshot each day at 03:30 UTC from the CLI, add `--daily-backup-at 03:30` to `mailserver run` or to your service installation options. Run `mailserver config` to check the active UTC schedule. Snapshots appear in `data/backups/daily-YYYY-MM-DD`. If the server starts after the scheduled time, it backs up the current UTC day. On restart it verifies an existing snapshot for that day. Server overview shows the worker state and the last daily backup operation completed since startup. When a snapshot or retention operation fails, the worker logs the error, displays the retry time and tries again after five minutes. A schedule lookup failure is shown separately and retried after one minute. Snapshots accumulate by default. Add `--backup-retention-days 7` to keep today and the preceding six UTC calendar days. Cleanup runs after the current day's snapshot passes verification. It applies to snapshots marked by this scheduler. Manual backups and daily snapshots from versions before retention support are preserved. A copy on a separate volume protects against loss of the server disk.

The verification command checks the database, referenced messages, keys, certificates and snapshot checksum. It streams message files and needs temporary disk space for one copy of the SQLite database.

To enable encrypted downloads in the administrator dashboard, start the server with `--backup-recipient AGE_PUBLIC_KEY`. The download uses the operator-configured key and a fresh online snapshot. Keep the recovery identity offline. To encrypt scheduled backups, set `--scheduled-backup-recipient AGE_PUBLIC_KEY` at startup. This applies to schedules set through the CLI or dashboard. Each encrypted file under `data/backups/daily-<recipient>/` includes its UTC date and SHA-256 ciphertext digest in the filename. The worker verifies the source snapshot and checks the encrypted file before publishing it. On restart it checks the current day's digest before retention. Retention only processes the active recipient's scheduled archives. After rotating the key, keep the old identity and manage the old recipient's files separately. Use the CLI verify and restore commands with the matching identity for a recovery drill.

The snapshot includes committed SQLite data, queued deliveries, original MIME messages, DKIM keys and certificates stored under the data directory. The server can continue receiving mail while the backup runs. Restore with a binary that supports the snapshot’s schema version. It verifies the snapshot checksum and DKIM key pairs before publishing the directory. During restore, the server checks FTS5 against the saved searchable text, rebuilds an inconsistent index and extracts missing search documents from the original messages. Old sessions expire on restore. Store the snapshot on a private volume. It contains unencrypted mail and key material. On Windows, the snapshot inherits its parent directory’s access permissions. Keep external TLS files, relay configuration, credential files and startup arguments with your deployment backup. Stop the old instance before starting delivery from a restored queue. Recipient deliveries recorded as complete in the snapshot stay complete. On startup, the restored queue retries deliveries captured in progress, using the restored DKIM key. A recipient may receive a duplicate if its server accepted the message before the sender recorded completion or after the snapshot was taken.

## Docker Compose installation

For a published version, download its `compose.yaml` release asset into a dedicated directory. It selects the matching GHCR image tag. To use a Docker Hub or private mirror image, put `RMAIL_IMAGE=namespace/image:version` in a `.env` file alongside it. Once that image has been published, run:

```sh
docker compose up -d --wait
docker compose exec mailserver cat data/keys/remote-setup.token
```

To build from a source checkout, run:

```sh
docker compose up -d --build --wait
docker compose exec mailserver cat data/keys/remote-setup.token
```

Open `https://127.0.0.1:8444/dashboard` and paste the one-time token into the setup form. Compare the self-signed certificate fingerprint with `docker compose logs mailserver` before creating the administrator. Setup consumes the token. On later visits, open `https://127.0.0.1:8444/` and sign in.

Compose publishes the development endpoints on host loopback. SMTP uses 2525, submission uses 1587 (STARTTLS) or 1465 (implicit TLS), and IMAP uses 1143 (STARTTLS) or 1993 (implicit TLS). Use the port variables in compose.yaml to change these host ports. The image runs as UID 10001. The named volume at `/var/lib/rmail/data` holds mail, SQLite, settings and keys. Use `docker compose down` to stop the stack while retaining the volume. Rebuild and restart with `docker compose up -d --build --wait`. The `--volumes` option on `down` deletes the stored data.

For internet deployment, configure the mail hostname and public port bindings, and mount your certificate chain and key read-only where UID 10001 can read them. Override the image command, keeping the required listeners and replacing `--local-tls` with `--hostname mail.example.org --tls-cert /run/tls/fullchain.pem --tls-key /run/tls/privkey.pem`. Configure DNS for that host. The container health check requires HTTP 200 from the internal dashboard on loopback port 8443 and bypasses proxy settings. It checks application readiness across certificate changes. To verify the public TLS identity separately, query `https://mail.example.org/api/health` using a client that trusts the issuing CA.

The Dockerfile targets Linux AMD64 and ARM64. On a Raspberry Pi 4 with a 64-bit OS, Compose builds the ARM64 image. When the target differs from the builder, Rust uses the target GNU linker. To build an AMD64 image on an ARM64 host, for example, run `docker buildx build --platform linux/amd64 --load -t rmail:amd64 .`.

To test an isolated installation, run `python3 tests/compose_smoke.py`. It checks the executable architecture, provisions a disposable Compose project, receives an inbound message and submits two authenticated messages using STARTTLS and implicit TLS. Through the published ports it checks that inbound SMTP rejects unauthenticated relaying before and after STARTTLS, submission requires encryption and authentication, and authenticated users can send only from permitted addresses. It compares message bodies, UIDs and UIDVALIDITY using IMAP with STARTTLS before container recreation and IMAPS afterward. It then restores an online snapshot into a fresh volume and starts the recovered server with only that volume mounted. The test checks the original mailbox identity and message UIDs, exclusion of later mail, and sign-in with the saved account.

To test an upgrade before updating a live installation, set `RMAIL_PREVIOUS_IMAGE` to the local tag of the earlier Blueberry Mail image for the same architecture and run the same test. For example, run `RMAIL_PREVIOUS_IMAGE=rmail:previous python3 tests/compose_smoke.py` from the new source checkout. The test creates mail and a snapshot with the earlier executable, switches the temporary project to the newly built image, verifies that the executable hash changed, and checks mailbox persistence and snapshot recovery.

To publish a versioned Linux AMD64 and ARM64 image, run **Container compatibility** manually on the matching version tag and choose **ghcr** or **dockerhub**. The workflow checks delivery and snapshot recovery, and the executable version on each native runner, then publishes both tested images under one version tag. For GHCR the image name is the lowercase repository path under `ghcr.io`. For Docker Hub, set the repository variable `DOCKERHUB_REPOSITORY` to `namespace/image` and repository secrets `DOCKERHUB_USERNAME` and `DOCKERHUB_TOKEN` to credentials with push access. A Git tag such as `v0.1.0` produces the image tag `0.1.0`. Push and pull request builds run the compatibility checks only.

### Updating a Compose installation

Keep the same installation directory and Compose project name so the new container mounts the existing mail volume. Before switching images, create and verify a snapshot using the running version:

```sh
snapshot="data/backups/pre-update-$(date -u +%Y%m%dT%H%M%SZ)"
docker compose exec -T mailserver mailserver backup "$snapshot"
docker compose exec -T mailserver mailserver verify-backup "$snapshot"
```

Copy the verified snapshot to protected storage outside the volume. Save the previous Compose file and image reference. Place the new release's `compose.yaml` in the installation directory, review any port or certificate overrides, and update `RMAIL_IMAGE` if you use a mirror. Pull the image before recreating the server:

```sh
docker compose pull mailserver
docker compose up -d --no-build --wait mailserver
docker compose exec -T mailserver mailserver version
docker compose exec -T mailserver mailserver status
```

If recovery is necessary after a schema migration, use the previous version and its pre-update snapshot in a fresh data directory. Preserve the updated volume for recovery of messages accepted after the snapshot.

## DNS configuration

In the DNS configuration form, a server administrator can select **Check public addresses** to query ipify over HTTPS from the server. The IPv4 and IPv6 lookups run independently. Choose an observed address to fill the form, verify that it also routes inbound mail to this host, then save. IPv6 publication still requires explicit confirmation. Manual entry works offline.

Use `mailserver dns export example.org > example.org.zone` to export the saved mail records for one domain while the server is running or stopped. Merge these records with your existing DNS zone. For a shared mail hostname outside this zone, the export lists its address records as comments for publication in the hostname’s own zone.

Run `mailserver dns check` to check the expected A, confirmed AAAA, MX and DKIM records for all active domains against the system DNS resolver. To check one registered domain, including a disabled domain, use `mailserver --data-dir ./data dns check example.org`. The report includes the local domain activation state. DNS verification can succeed for a disabled domain. The command reads the local configuration while the server is running or stopped and prints JSON containing expected records, statuses and detected conflicts. It leaves the dashboard verification history and schedule intact. Exit code 0 means all generated records verified, 3 means attention is needed or no active domains were found, and 1 indicates a local error. If a registered domain’s saved configuration cannot be loaded, its report contains the domain name and the error code `dns_configuration_unavailable`. Other domains still receive individual reports. Add `--mx` to list the currently published MX priorities and hosts, even before saving local DNS settings. The DNS configuration screen provides the same lookup under **Inbound SMTP → Show published MX records**. Add `--policies` to inspect SPF and DMARC publication as well. In this mode exit code 0 also requires both policies to be published at the domain itself. A parent DMARC policy is reported for review. Use `--reverse` to check PTR and forward-confirm each published address. This option requires at least one published address and both lookups to verify for each address to exit with code 0. Both options can be combined. Sender authorization and SMTP connectivity require separate tests.

Open Domains and choose DNS configuration for a domain. Enter the shared mail hostname and public addresses, then save to generate the DNS records. Confirm external IPv6 connectivity before publishing an AAAA record. Copy the host and value separately or export the mail records as a BIND zone file. Each generated record shows its purpose and suggested TTL in seconds. The setup guide and BIND export use the same TTL. The downloadable setup guide includes the latest check status and local check time for each generated record. A record with no matching check is marked as unchecked. Verify DNS queries the system resolver and shows the number of matching generated records alongside the individual results. This screen supports A, AAAA, MX and DKIM TXT records. Enable automatic rechecking to check immediately and retry while the DNS page is visible. Retries start at 30 seconds and back off to 15 minutes. Rechecking stops once every generated record matches or you leave the page. Once a domain has saved DNS settings, the server also queries its configured resolver in the background for active domains. Healthy records are checked every six hours. Other results retry after one minute, doubling to a one-hour maximum. The schedule survives server restarts. Failed checks include localized next steps. When DNS returns multiple TXT records for a DKIM selector, a null MX, or a CNAME at the expected record name, the dashboard identifies the conflict. Check reverse DNS tests the PTR hostname and, after a match, forward resolution back to each published IP. PTR changes are made with the IP provider. Check SPF and Check DMARC are available before the hostname and addresses are saved. Check SPF inspects the domain’s existing TXT records and flags duplicate or malformed policies. Confirm all outbound addresses to generate a direct-delivery policy when SPF is missing. For external relays, merge the provider’s instructions into the domain’s single SPF record. Check DMARC reads published TXT data and inspects ancestor names before suggesting a new monitoring policy. Existing data, ambiguous results and lookup failures suppress the suggestion. This publication check does not authenticate incoming mail. Choose your DNS provider above the records to see its entry instructions and official guide. Download setup guide saves a UTF-8 text file in the current dashboard language with the saved records, selected provider’s instructions, inspected MX hosts and priorities, observed SPF and DMARC policy values, and reverse DNS steps. The generic guide works with other authoritative DNS hosts. DNS provider registration remains manual. Selecting AWS Route 53 formats MX and TXT values for its console, including long DKIM keys. Copy all records also includes SPF and DMARC suggestions from completed checks for this domain. When a policy suggestion is present, Export zone file looks it up again. The download includes the TXT record only if its owner and suggested value still match. A changed policy or unavailable resolver stops that download. The check uses the server resolver and its DNS cache, so changes can take up to the cached record lifetime to appear.

The domain configuration page shows the active mail listener certificate’s expiry and whether it covers the configured mail hostname. Reopening the page reads the certificate currently in use, including after a certificate reload.

Inbound SMTP checks SPF using the connecting IP and envelope sender domain. For an empty reverse path it uses the SMTP greeting domain. In webmail, **SPF sender check** shows the identity and locally observed result. The system resolver handles policy queries and the server accepts mail under its usual delivery rules if SPF fails or DNS is unavailable.

In webmail, choose **From** to send using your mailbox address or an assigned alias. Drafts remember the selection across sessions. Removing or reassigning an alias prevents a saved draft from sending with it. Select another address to send the draft. Replies start with the first address in the original To or Cc that belongs to your mailbox. When none matches, they use your primary address. Reply all removes your primary address and currently assigned aliases from the recipient list.

After the composer saves your edits, **Download draft (.eml)** downloads that revision as a MIME message, including attachments and Bcc recipients. You can import the file into another mail client. A partially typed recipient field is preserved as an empty address group with the typed text as its label. Complete the addresses before sending. For a message saved to Drafts by an IMAP client, open it in webmail and choose **Edit a plain-text copy**. The new draft keeps its recipients and attachments. You can discard the copy and reopen the original.

If a draft changes in another tab, choose **Save a copy** to keep the text and attachments shown in your editor. The original stays available in Drafts. If an attachment has been removed from the original, **Save a text-only copy** preserves your local edits.

Server administrators can open **Server overview → Recent administrator activity → Audit log** to search by administrator or target, filter by action, and page through recorded domain, account and administrator changes. Changes to storage or daily sending limits identify the administrator and the affected domain or account. Saving the same limits again leaves the audit history unchanged. **Download full audit log** exports the recorded history as newline-delimited JSON, newest first, regardless of the screen filters.

Open **Domain mail traffic** in the domain list for up to seven UTC days of history, starting with schema 38 or the creation of the domain. Each accepted inbound message counts once per addressed domain, including alias and catch-all delivery. Authenticated submissions count once for the envelope sender’s domain. Automatic Spam deliveries count distinct mailbox copies. The domain table also counts each distinct external forwarding delivery when it enters the queue. Retries do not add to this count. Measurement starts when schema 54 is installed, so the first UTC day may be partial. The monthly summary shows up to twelve UTC calendar months, newest first, with zeroes for months without accepted forwards. The first measured month and the current month are labeled partial. The server administrator and administrators assigned to the domain can also read the summary at `GET /api/domains/{domain}/forwarding-usage`.

Inbound SMTP verifies DKIM signatures using the system DNS resolver and stores each signing domain and result alongside the message. Open **DKIM signatures** in webmail to see the local observations. Message bodies are hashed in chunks. Verification shares four slots, limits the header block to 256 KiB and checks up to eight signatures per message. Resource limits and DNS errors leave the message eligible for ordinary delivery. DKIM signatures identify signing domains. Open **DMARC author check** to see whether a locally authenticated domain aligns with the visible author, along with the applicable domain policy. If the local DMARC result is Fail and the effective policy is quarantine or reject, Blueberry Mail accepts the message into the recipient’s Spam folder and skips automatic forwarding. This takes precedence over envelope sender exceptions. Other DMARC outcomes use the normal sender rules.

Saving DNS settings also provisions the domain’s outbound DKIM key. Publish the generated selector TXT record so recipients can verify signatures. For a configured domain, the queue signs outgoing messages before SMTP delivery through either a relay or the recipient’s MX. If the private key is unavailable or differs from the saved public key, delivery waits for a retry. A relay that rewrites signed content can invalidate the signature.

Domain ownership can be checked independently of the mail host configuration. In DNS configuration, choose **Show verification record**, publish the displayed TXT at its exact name, then choose **Verify ownership**. After you request the record, the wizard shows its full name and relative host on subsequent visits. Copy all records, the downloadable setup guide, and dashboard and CLI zone exports include the saved ownership TXT. Exporting a domain before requesting verification leaves the challenge uncreated. The record stays stable across restarts. The date is the last successful observation. A fresh lookup reports its own result, including missing DNS or a resolver outage. Run `mailserver dns ownership example.org` to inspect the saved challenge and its current DNS status from the command line. It works with the server running or stopped. The command leaves the challenge and the last successful dashboard verification timestamp unchanged. Exit status 0 means the TXT value matched, 3 means attention is needed (including a challenge that has not been requested), and 1 indicates a local error. Recording ownership does not enable external forwarding.

## Native compatibility builds

The native CI workflow builds the embedded dashboard, runs the release-mode Rust test suite on Linux (x86_64 and ARM64), macOS ARM64 and Windows x86_64, and packages each passing target. The server integration test provisions a disposable instance, exercises SMTP and IMAP, takes a live backup and reads an attachment from the restored mailbox.

Each successful job produces a CI artifact containing a ZIP (Windows) or TAR.GZ (macOS and Linux) with its SHA-256 checksum and a CycloneDX 1.6 SBOM. The SBOM is available separately and inside the archive. It identifies the executable by hash and inventories third-party Cargo and npm lockfile entries across build, test and platform targets. Native packaging requires Python 3.11 or later. Extract the binary from that archive and run `mailserver version` to identify the build. These artifacts are available from the corresponding workflow run.

To prepare a GitHub draft release, run **Native compatibility** manually on the existing tag matching the workspace version (for example, `v0.1.0`) and select **Prepare a GitHub draft release**. After all four native jobs pass, the workflow stages their archives, standalone SBOMs and a combined `SHA256SUMS` file. It checks the tag commit, per-archive checksum, packaged executable hash and SBOM identity before creating the draft. An operator reviews the draft and publishes it separately.

### Updating a native installation

1. Download the archive for the installed OS and CPU, plus `SHA256SUMS` from the same release. Compare the archive's SHA-256 with the entry for its **exact filename**. On macOS use `shasum -a 256 <archive>`, on Linux use `sha256sum <archive>`, and in PowerShell use `Get-FileHash -Algorithm SHA256 -LiteralPath <archive>`. Extract the verified archive to a separate directory and run the extracted binary with `version` to check the intended release.
2. Record the current binary path, data directory and startup arguments. Keep the previous binary and any externally stored certificates and relay configuration. Stop the service with the installed binary and its existing data directory (`mailserver --data-dir <data> service stop`), or gracefully stop the foreground process. Confirm `mailserver --data-dir <data> status` prints `Stopped` (exit code 3).
3. Using the installed binary, run `mailserver --data-dir <data> backup <new-snapshot>` and `mailserver verify-backup <new-snapshot>`. Stopping before the final snapshot ensures it includes the last accepted mail. Store it outside the installation and data directories with restricted access.
4. Replace the executable at the registered path. Preserve its owner, permissions and any platform-specific low-port binding configuration. Start it using the original arguments or `mailserver --data-dir <data> service start`. Startup migrates the existing database. Check `version`, `--data-dir <data> status`, the dashboard health endpoint and a test mailbox before resuming normal traffic.
5. If recovery is needed, stop the new binary and retain its data directory. With the **previous binary**, run `mailserver --data-dir <fresh-directory> restore <new-snapshot>` followed by `mailserver --data-dir <fresh-directory> doctor`. Start a single instance on the recovered data using the saved listener and service settings. Mail accepted after the snapshot remains in the retained directory. Restored users sign in again and generate new app passwords for their mail clients.

To rehearse an upgrade with two local builds, run `python3 tests/native_upgrade.py /path/to/previous/mailserver /path/to/new/mailserver` from the repository root. The test creates a disposable domain and account, submits a MIME message with a Korean subject and binary attachment, and checks the original bytes, IMAP flags, UID and UIDVALIDITY after upgrading. It also checks the domain hostname, public address, DKIM selector and public key, and the mailbox language preference. It also restores the pre-upgrade backup into separate directories with each binary and checks that the upgraded server accepts new mail.

To test migration from a local Docker image to a native build, run `python3 tests/container_to_native.py <previous-image> /path/to/new/mailserver`. The source image must support remote bootstrap and online backup. The test uses disposable loopback ports, copies the backup out of the container, restores it with the native executable and checks mail delivery after a restart.

## Automatic TLS with Let's Encrypt

Blueberry Mail can obtain and renew a certificate for the shared mail hostname through HTTP-01 or DNS-01. For HTTP-01, publish that hostname's A record and any working AAAA record first. Forward public TCP port 80 to the HTTP challenge listener. For the example below the internal port is 8080. Blueberry Mail opens this listener during validation and serves only the active challenge. The dashboard and mail clients continue using TLS on their own ports.

```sh
mailserver run --data-dir ./data --hostname mail.example.org \
  --acme-http-listen 0.0.0.0:8080 --acme-agree-tos --acme-staging \
  --remote-dashboard --https-listen 0.0.0.0:8443 \
  --imaps-listen 0.0.0.0:1993 --submissions-listen 0.0.0.0:1465
```

Replace the example hostname with yours. To cover other hostnames on the same server, repeat the option for each one, for example `--acme-name imap.example.org --acme-name smtp.example.net`. Point each name to the HTTP challenge listener. On restart a changed set of names triggers a replacement certificate. Reordered or repeated names reuse the current certificate. The command sends that hostname to Let's Encrypt and accepts its subscriber agreement. The staging authority issues test certificates. After checking validation, omit `--acme-staging` to request a publicly trusted certificate. The environments use separate account credentials and identities. In Docker, publish `80:8080` and pass the same ACME options in place of `--local-tls`.

For DNS-01, replace `--acme-http-listen ADDRESS` with `--acme-dns-hook /absolute/path/to/program`. Blueberry Mail calls the executable directly with three arguments: `present` or `cleanup`, the fully qualified TXT record name (with trailing dot), and the challenge value. On Windows, supply an executable with the `.exe` extension. Configure DNS provider credentials in the program’s environment or private configuration.

The program must add or remove only the supplied TXT value, preserve other values, and allow repeated calls. For `present`, wait until authoritative DNS serves the value before exiting successfully. Each invocation has a two-minute timeout. Blueberry Mail journals outstanding changes before invoking the program so it can retry cleanup after interruption. Restart with the same data directory and hook to recover pending cleanup.

In **Server overview → System status**, administrators can see the ACME environment, hostnames, challenge method and live renewal state. Scheduled renewals and retries show the next attempt in local time. A separate row shows the certificate used by the dashboard connection. Run `mailserver config` with the active data directory to see the selected challenge address and staging setting. With CLI-managed ACME, initial issuance completes before the configured TLS listeners start. On restart Blueberry Mail reuses an existing valid identity. It requests renewal when one third of the certificate lifetime remains, then switches new connections to the replacement. If renewal fails, Blueberry Mail retains the active certificate and retries in an hour. Account credentials under `data/keys` and the combined private key and chain under `data/certificates` are included in server backups. Keep the data subdirectories on the same filesystem for atomic publication.

For a local dashboard or a deployment using `--local-tls`, open **Server overview → System status → Configure automatic certificates**. Enter the DNS hostnames and HTTP-01 listener address. Public TCP port 80 must reach this listener for every name. In Docker, for example, publish `80:8080` and enter `0.0.0.0:8080`. Choose staging or production, review the subscriber agreement and submit the request. Staging certificates require a test trust store. Issuance runs in the background. The shared HTTPS and configured mail TLS listeners use the new certificate on subsequent connections. The separate loopback dashboard retains its local identity. The form can change the names, address and CA environment. File-managed TLS and CLI-managed ACME use their operator-supplied configuration.

## Development build watcher

Run `python3 scripts/dev_watch.py` from a development checkout with Rust, Node.js and npm installed. It builds frontend assets, compiles the release binary and serves the dashboard at `https://127.0.0.1:8443/` using the checkout's `data/` directory. Changes to Rust sources, migrations, manifests and frontend sources trigger another build. A successful build gracefully restarts the running server. A failed build leaves the previous server available. Stopping the watcher stops its child server.

For development over Tailscale, set `RMAIL_TAILSCALE_IPV4` to this machine’s Tailscale IPv4 address. Place its matching certificate and private key in `data/certificates/tailnet/dashboard.crt` and `dashboard.key`. The watcher binds HTTPS on 8443, IMAPS on 1993 and implicit-TLS SMTP submission on 1465 to that address. The local dashboard remains available on loopback. Sign in to a mail client with the full mailbox address and its password. To accept incoming SMTP on the tailnet, set RMAIL_TAILSCALE_SMTP_PORT=2525 in the watcher environment and restart it. This binds the inbound listener to the selected Tailscale IP and advertises STARTTLS with the configured certificate.


## Start the local dashboard

```sh
cargo build --release --locked
./target/release/mailserver
```

Open `https://127.0.0.1:8443/`. On Windows, run `target\release\mailserver.exe`. The first launch creates a private TLS identity under `data/certificates/` and prints its SHA-256 certificate fingerprint. The browser will flag the self-signed certificate. Compare the certificate’s SHA-256 fingerprint with the local terminal output before entering credentials, or supply an already trusted certificate as shown below.

The server reuses the local identity on restart and replaces it on startup when it has 30 days or less remaining. The new fingerprint appears in the terminal. Keep `dashboard-local.pem` private because it contains the key. The generated identity covers localhost, 127.0.0.1 and ::1 and is used by the local web dashboard. The explicit `--local-tls` option also enables this identity for mail listeners and remote token-protected setup.

Use `run --data-dir /path/to/data` to select storage. To run the queue worker alone, use `run --no-dashboard`. An explicit mail listener enables only the requested listeners. Add `--https-listen 127.0.0.1:8443` to serve the dashboard alongside mail. If port 8443 is occupied, choose another loopback port with `--https-listen`.

To enable inbound SMTP, supply a listen address and server hostname. An existing PEM chain and key enable STARTTLS.

```sh
./target/release/mailserver run --data-dir ./data \
  --smtp-listen 127.0.0.1:2525 --hostname mail.example.org \
  --tls-cert /path/to/fullchain.pem --tls-key /path/to/privkey.pem
```

To add another address for a mailbox, open **Domains → Email aliases**, enter the alias name and select a destination mailbox in that domain. Mail delivered through the alias stays in that mailbox after the alias is removed. The listener accepts active local accounts and same-domain aliases provisioned through Mail Core. It stores one immutable original for all recipients and commits their inbox entries together. By default, unknown recipients are rejected at RCPT. Under **Domains → Email aliases → Catch-all address**, a domain administrator can select a destination mailbox for unregistered addresses and disable it later. The setting defaults to off. Mailbox quota or storage failures during DATA roll back the whole envelope. This listener does not advertise SMTP AUTH or relay mail to external addresses.

Signed-in users can open **Account security** to see their active web, IMAP and submission sessions, end another session, review sign-in outcomes and change their password. Changing a password signs out all sessions of that account.

### Recover a password locally

Stop the server and run the following command on the host with access to its data directory. Supply the administrator login or the primary email address of the mail account.

```sh
./target/release/mailserver reset-password --data-dir ./data admin@example.org
```

The command prompts twice with hidden input. For automation, pass `--password-stdin` and redirect one UTF-8 password line from a protected source. Resetting the password revokes all existing sessions for that principal and preserves mailbox contents, account activation status and other users’ sessions.

### Check local status

`mailserver config --data-dir ./data` prints the running instance’s hostname, default delivery mode and bound protocol addresses as JSON. When per-domain routes are configured, the `domain_delivery` object lists each sender domain with its active `relay` or `direct_mx` mode. Other domains use `default_delivery`. Ports selected automatically at startup appear with their assigned numbers. Run this locally with access to the data directory.

`mailserver status --data-dir ./data` reports `Running` (exit 0), `Stopped` (3), or `Uninitialized` (4). Other access or filesystem errors exit with code 1. The command checks the running process’s OS lock and can be used without an HTTPS listener. It leaves the data directory untouched. Offline maintenance commands do not register as running servers.

When HTTPS is enabled, `GET /api/health` checks whether the local API and SQLite worker can read the account registry and returns HTTP 200 with `{"status":"ready"}`. Storage failure or exhausted request capacity returns 503. Public mail reachability and outgoing delivery require separate checks.

### Remote dashboard setup

For a VPS or container, enable remote access explicitly and supply a certificate trusted by the client for the dashboard hostname:

```sh
./mailserver run --data-dir ./data --remote-dashboard \
  --https-listen 0.0.0.0:8443 \
  --tls-cert /path/to/fullchain.pem --tls-key /path/to/privkey.pem
```

On the server, read `data/keys/remote-setup.token` privately. Open `https://your-dashboard-host:8443/dashboard` and paste the token in the setup form. On a multi-user host, restrict access to the data directory to the server account. The dashboard removes the fragment from the current history entry and uses the token to create the first administrator over HTTPS. If you reload before submitting, reopen the setup link. Each restart before setup creates a new token. Successful setup consumes it and removes the token file. On subsequent visits use the ordinary dashboard URL and sign in.

### Local administration

To use your own certificate, start the HTTPS listener on loopback with a PEM certificate and key. Connect using a hostname covered by that certificate.

```sh
./target/release/mailserver run --data-dir ./data \
  --https-listen 127.0.0.1:8443 \
  --tls-cert /path/to/fullchain.pem --tls-key /path/to/privkey.pem
```

When using `--tls-cert` and `--tls-key`, install renewed PEM files at the same paths. Blueberry Mail checks the chain every ten seconds. A changed chain with current validity dates and a matching private key takes effect at the next full handshake on HTTPS, SMTP and IMAP. Open sessions continue. When a replacement fails to load, Blueberry Mail keeps the active identity, logs a warning and retries. For container deployments with atomic file replacement, mount the containing directory so the new files are visible inside the container.

Open `https://localhost:8443/` when the certificate covers localhost. On first launch, select a language, create an administrator, register a domain and create its first mail account. Returning administrators sign in to view the domains and accounts they manage. The interface supports English, Korean, Japanese, Simplified Chinese and Traditional Chinese. Signed-in language preferences survive a server restart.

The binary embeds the compiled dashboard from `frontend/dist/`. To rebuild it after modifying the UI, run:

```sh
npm ci --prefix frontend
npm run check --prefix frontend
npm test --prefix frontend
npm run build --prefix frontend
cargo build --release --locked
```

For the browser integration test, set `RMAIL_BROWSER` to a Chromium executable and run `npm run test:browser --prefix frontend`. The test starts the release binary with a temporary database and verifies the generated dashboard identity across restart using its public-key pin.

| Method and path | Request or result |
| --- | --- |
| GET /api/preferences/sessions | Lists the caller’s active web, IMAP and SMTP sessions with the current session marked |
| DELETE /api/preferences/sessions/{id} | Revokes one of the caller’s sessions by its management ID |
| GET /api/preferences/login-history | Returns up to the latest 100 sign-in outcomes for this account, newest first |
| PUT /api/accounts/{account}/password | Resets a managed mailbox password and revokes its sessions. In Accounts, choose Reset password next to the mailbox. Domain administrators can reset ordinary accounts in their assigned domains. A server administrator can also reset accounts with administrator privileges. |
| PUT /api/preferences/password | Changes the signed-in principal’s password with `current_password` and `new_password`, then revokes all sessions for that principal |
| GET /api/setup | Returns `setup_required` and `default_locale`, plus `setup_token_required: true` during remote bootstrap |
| POST /api/setup | Creates the first administrator with `login`, `password` and optional server UI `locale` |
| POST /api/session | Signs in with `login` and `password` and sets a secure session cookie |
| GET /api/session | Returns `server_admin` and `domain_admin` for the current session |
| DELETE /api/session | Revokes the session and expires the cookie |
| GET, PUT or DELETE /api/preferences/language | Read, set (`{"locale":"ko"}`) or clear the signed-in user’s UI language |
| PUT /api/settings/language | A server administrator sets the default UI language |
| GET /api/domains | Lists domains managed by the caller, including account counts, active status, used bytes and quota |
| POST /api/domains | A server administrator supplies `name` and optional byte `quota` and receives a domain ID |
| POST /api/domains/{domain}/accounts | An administrator for the domain supplies `local`, `password` and optional byte `quota` and receives an account ID |
| GET /api/domains/{domain}/accounts | Lists account IDs, addresses, active status, used bytes and quotas in the managed domain |
| DELETE /api/domains/{domain} | Server administrators confirm the domain name with `{"name":"example.org"}`. The dashboard also sends the opaque `membership` value from the domain list. A changed account list returns HTTP 409 with `domain_accounts_changed`. Removes its accounts and local DNS configuration in one transaction. The same delivery safeguards as account deletion apply. |
| PATCH /api/domains/{domain} | A server administrator enables or disables a domain with `{"active":true}` or `{"active":false}` |
| GET /api/domains/{domain}/aliases | Lists aliases in local-name order with their target account IDs and addresses |
| POST /api/domains/{domain}/aliases | An administrator of the domain creates a local alias with `local` and target `account` |
| DELETE /api/domains/{domain}/aliases/{local} | Removes the named alias and preserves the target mailbox and its messages |
| GET /api/domains/{domain}/catch-all | Returns the destination account ID or `null` when disabled |
| PUT or DELETE /api/domains/{domain}/catch-all | Set the destination with `{"account":123}` or disable catch-all |
| GET or PUT /api/domains/{domain}/quota | Domain and server administrators can read usage and limits. Server administrators can update either limit. |
| GET or PUT /api/accounts/{account}/quota | Server administrators and the account’s domain administrators can read usage and update limits. |
| GET /api/accounts/{account}/deletion-preview | Server or assigned domain administrators can inspect the address, alias count, catch-all status, folders, stored messages, web drafts and outstanding recipient deliveries. Each pending or sending recipient counts once. |
| DELETE /api/accounts/{account} | Confirm the full primary address with `{"address":"user@example.org"}`. Permanently removes the account, its mailbox entries, drafts, aliases, credentials and sessions. Pending or active recipient deliveries and outstanding failure notices return HTTP 409 with `outstanding_deliveries`. A mismatched confirmation returns HTTP 409 with `deletion_confirmation`. Domain deletion uses the same codes. |
| PATCH /api/accounts/{account} | An administrator for the account’s domain enables or disables it with the same payload |
| GET /api/domains/{domain}/administrators | Lists the accounts granted management of the domain, available to server administrators |
| PUT or DELETE /api/domains/{domain}/administrators/{account} | A server administrator grants or revokes domain management |
| PUT /api/tls/enrollment | Server administrator requests HTTP-01 issuance with hostnames, listener address, CA environment and subscriber agreement consent. Returns HTTP 202 once the configuration is saved. |
| GET /api/statistics/overview | Returns both statistics views and available bytes on the data volume for the server administrator |
| GET /api/statistics/runtime | Server administrators can read the running version, uptime in seconds, and current SMTP (including submission) and IMAP connection counts |
| GET /api/admin/mailbox/{folder}/{uid}/preview | Signed-in server administrators can read message bodies across all hosted domains using their administrator session. |
| GET /api/statistics | Server administrators can read domain and account counts, logical mailbox bytes and recipient counts by queue state |
| GET /api/backups | Server administrators can page through saved snapshot names with `after` and `limit`. |
| POST /api/backups/{name}/restore | Restore a verified snapshot into a new server data directory under `data/restores/{name}`. The running server continues using its original data. |
| POST /api/backups/{name}/verify | Verify a server-side backup as a server administrator. |
| PUT /api/backups/{id} | Server administrators create a full server-side snapshot using a canonical lowercase UUID. Retrying the same ID verifies the existing snapshot. |
| GET /api/queue | Server administrators can page through per-recipient delivery metadata using `after` and `limit` |
| GET /api/queue/policy | Read the server-wide delivery retry policy |
| PUT /api/queue/policy | Update initial_minutes, maximum_minutes and lifetime_days as a server administrator |
| POST /api/queue/{entry}/retry | Make a pending or failed delivery eligible for another attempt |
| POST /api/queue/{entry}/cancel | Cancel a pending delivery |

Directory lists return `items` and `next`. Pass the last response’s non-null `next` as the `after` query parameter to continue. The default page size is 50 and `limit` accepts 1–200. Use the Domains or Accounts list to disable or enable delivery and login. Disabling a domain preserves each account’s individual setting, including mailboxes that were already disabled. Previously accepted outbound recipients remain in the delivery queue. Retries and failure reporting continue while the sender is disabled. Account and domain deactivation revoke affected account sessions. The next web request requires a fresh login. IMAP and SMTP submission close a revoked connection on its next command, and IMAP IDLE also checks for revocation while waiting. Revoking a domain grant takes effect on the next management request.

Open **Domain limits** from the domain list or **Account limits** beside a mailbox to view usage and change its limits. Storage supports bytes, MiB and GiB.

The quota endpoints accept `quota` (storage bytes), `daily_limit` (authenticated submission recipients per UTC calendar day), or both. GET returns decimal strings for both limits, used bytes and recipients charged today. PUT accepts integers or decimal integer strings to preserve 64-bit precision. Omitted limits keep their previous values. A zero limit means unlimited at that level. Domain and account lists include `sent_today` and `daily_limit`. Local and remote envelope recipients count on accepted submission, including submissions from aliases. Queue retries and incoming mail do not consume the sending budget. Both account and domain limits apply when delivering messages. Lowering a limit below current usage preserves stored messages and prevents further growth until enough space becomes available or the limit is raised.

Catch-all is disabled by default. When enabled, only unregistered recipient addresses in that domain route to its selected account. Explicit addresses retain precedence, including addresses linked to disabled accounts. Authenticated sending still requires an owned address or alias.

Alias pages use the last local name as their cursor. URL-encode the cursor when passing it in `after`, including any plus sign.

Session and login-history lists use the same `items`, `next`, `after` and `limit` pagination fields. Timestamps are Unix seconds. Sessions created before this feature retain their expiration and have an unknown source and a null creation time. A login-history entry records time, protocol and success for a known active account after a password check. Requests rejected before credential verification have no entry.

Open **Domains → Server overview** to see current connections, resident process memory, mailbox storage, free disk space and delivery counts. While the dashboard is enabled, the server samples process CPU time every five seconds, including when the dashboard is closed. One fully occupied core corresponds to 100%. After a sampling gap longer than 30 seconds, the next sample establishes a fresh baseline. The memory reading comes from the operating system and includes shared resident pages. An unavailable reading is displayed as such. The overview also shows the current HTTPS listener’s leaf certificate expiration in your local time and flags its final 30 days. The visible page refreshes every 15 seconds and keeps the last successful sample time if a refresh fails.

Server administrators can open **Domains → Mail queue** to review recipients and manually retry or cancel eligible deliveries. Use **Delivery status** to list pending, sending, accepted, failed or cancelled recipient deliveries. Enter a full recipient address to find deliveries to that mailbox. Clear the field and search again to include all recipients. The optional `state` and `recipient` query parameters on `GET /api/queue` apply together before pagination. The address matches the SMTP envelope recipient exactly, ignoring case in the domain. Each item includes the envelope sender and recipient, state, attempt count, due time (Unix seconds), and last SMTP reply code when available. For deferred deliveries, the queue also shows the enhanced SMTP status supplied by the receiving server, such as `452 4.2.2` for a full mailbox. Retrying schedules a worker attempt. A remote SMTP acceptance updates delivery status but cannot confirm inbox placement.

Send JSON request bodies with `Content-Type: application/json`. Include `X-RMail-Request: 1` for all mutations. Browsers must use the same origin. Local bootstrap is available until the first administrator is created. Remote bootstrap also requires the current `setup_token` in the JSON request. Authenticated requests use the `__Host-rmail` cookie.

The domain DNS configuration screen lists active inbound SMTP, IMAP and submission ports, identifies loopback-only listeners, and shows which client ports use STARTTLS or implicit TLS. For a custom inbound port, the dashboard and downloadable DNS guide show the public TCP port 25 and the configured listener port together. Internet reachability requires an external check.

When an MX host or TLS relay advertises SIZE, queued delivery declares the bytes following the stored Return-Path plus any DKIM or forwarding header added for this attempt. When this exceeds a fixed limit advertised by a peer, Blueberry Mail skips that peer before sending the envelope. Direct delivery tries the remaining MX hosts. If every reachable candidate advertises an insufficient limit and all candidates were checked, the queue reports 5.3.4. A temporarily unavailable alternative keeps the message eligible for retry.

### IMAP mailbox access

Sign in to webmail and open **Mail client settings** in the mailbox navigation. The Mailbox storage section shows your current usage and effective limit in bytes. A finite limit includes the effect of other mailboxes sharing the domain quota. Reopening the screen refreshes the available space. Copy the email address, incoming and outgoing listener ports, and TLS modes into your mail client. When two-factor authentication is enabled, the guide and copied settings direct the user to create an app password in Account security for IMAP and SMTP. The guide and its copied settings flag certificate name mismatches and validity warnings for each displayed endpoint. When a listener binds to a specific network IP and the certificate covers that IP but omits the configured domain hostname, the guide displays the IP. A loopback listener accepts connections on the server itself. For remote clients, use the port published by Docker or your router and a hostname covered by the mail certificate.

Enable STARTTLS and implicit TLS with the same PEM certificate used by SMTP. Both listeners require encryption before login.

```sh
./target/release/mailserver run --data-dir ./data \
  --imap-listen 127.0.0.1:1143 --imaps-listen 127.0.0.1:1993 \
  --tls-cert /path/to/fullchain.pem --tls-key /path/to/privkey.pem
```

New accounts subscribe to Inbox, Sent, Drafts, Archive, Spam and Trash at creation. Clients that display subscribed folders can discover all six immediately. Subscriptions are saved per account. Existing accounts keep their selected folders.

To exercise Thunderbird against an isolated copy of the server, point `RMAIL_THUNDERBIRD` at its executable and run `cargo test --locked -p rmail-imap --test clients thunderbird -- --ignored`. Each test uses Python 3 and a disposable Thunderbird profile. They exercise authenticated SMTP submission and IMAP over both implicit TLS and required STARTTLS. They check the offline message and attachment, then verify read flags and mailbox copy and move results from an independent session. They also upload two revisions of a draft through Thunderbird, mark the earlier UID deleted, and read the remaining Korean subject, body and binary attachment over an independent IMAP connection. Each transport test also opens the headless Thunderbird compose window, saves an initial draft and waits for its one-minute autosave timer after editing. It reopens the updated draft and checks the stored MIME and attachment over IMAP. Allow about two minutes for the two autosave intervals. Both modes were exercised with Thunderbird 153.8.0esr on macOS ARM64.

IMAP SEARCH and UID SEARCH accept UTF-8, US-ASCII, ISO-8859-1, Windows-1252, EUC-KR, Shift_JIS, EUC-JP, ISO-2022-JP, GB18030, GBK and Big5 search strings. Clients can also use common labels for these encodings, including GB2312 for GBK. Clients can search decoded headers and message text even when the query and message use different encodings.

In **Mail accounts**, choose **Delete account** to see how many stored messages, drafts and outstanding deliveries belong to the mailbox. Enter the full primary address to confirm permanent removal. In **Domains**, a server administrator can choose **Delete domain**, review the account count and enter the domain name to remove it together with its accounts. Cancel the prompt to keep the account or domain.

Sign in with the full mail account address. The setup administrator signs in to the dashboard and needs a separate mail account to use IMAP or SMTP submission. SMTP and IMAP share mailbox contents and flags. The listener supports IDLE notifications, streaming APPEND, UID-based reads, envelope and MIME structure queries, partial reads and per-part attachment retrieval, MIME-aware body, header and sent-date searches, folder management and subscriptions, session-specific recent messages, flag updates, copy, move and expunge. UIDPLUS reports destination UIDs after append, copy and move. Clients can use UID EXPUNGE to remove selected messages marked for deletion while preserving other pending deletions. Full IMAP4rev1 compatibility is pending, including desktop and mobile client testing. Python 3 is required only for the standard-library client integration test.

### Submission and outbound relay

IMAP and SMTP submission allow 60 seconds from connection setup to successful authentication, including TLS negotiation. Ordinary commands and unsuccessful login attempts leave the deadline in place. Server-to-server SMTP uses its own session limits.

IMAP clients can request `STATUS folder (MESSAGES SIZE UIDNEXT)` to see message count, total stored message bytes and the next UID. Copies count in each folder that contains them. Messages flagged for deletion count until they are expunged.

Use `HELP` on an SMTP connection to list commands, or `HELP MAIL` for envelope syntax. After EHLO, the list reflects STARTTLS and authentication availability for that connection.

SMTP reception and submission advertise PIPELINING after EHLO. Clients can send the envelope and multiple recipient commands together and receive one ordered response per command. They can send the message body after the server replies with 354.

Start the submission listeners with a certificate. Port 587 upgrades with STARTTLS and port 465 negotiates TLS immediately. Both advertise SASL PLAIN only inside TLS. A mail account may submit from its own address and aliases.

```sh
./target/release/mailserver run --data-dir ./data \
  --hostname mail.example.org \
  --submission-listen 127.0.0.1:587 --submissions-listen 127.0.0.1:465 \
  --tls-cert /path/to/fullchain.pem --tls-key /path/to/privkey.pem \
  --relay-host smtp.provider.example --relay-port 587 \
  --relay-user relay-account --relay-password-file /path/to/private/relay-password
```

Use an operator-owned, access-restricted file for the relay password. The relay client verifies the peer certificate using the platform trust store and requires STARTTLS by default. Set `--relay-implicit-tls` for a relay using implicit TLS. A single process can run both submission and inbound SMTP by also supplying `--smtp-listen`.

Without a default relay, the worker looks up each external recipient's MX records through the system resolver and connects to port 25. An empty MX answer falls back to the domain's A/AAAA records. An explicit null MX or NXDOMAIN produces a delivery failure. Temporary DNS failures are retried. Direct delivery uses STARTTLS with certificate validation when advertised and standard plaintext SMTP for peers without STARTTLS. Relay credentials are confined to their configured relay.

Use `--delivery-routes routes.json` to override the default for specific envelope sender domains. Relative password paths resolve from the routes file's directory. For example:

```json
[
  {"domain":"example.org","mode":"relay","host":"smtp.provider.example","port":587,"username":"example-org","password_file":"secrets/example-org"},
  {"domain":"example.net","mode":"direct"}
]
```

Before restarting the server, run `mailserver check-routes --delivery-routes routes.json` with the same hostname and default relay options used by the service. The command checks route syntax, duplicate sender domains, relay endpoint syntax and credential files. Empty credentials and embedded NUL bytes are rejected. Its JSON output lists the default delivery mode and per-domain overrides. It runs offline and leaves the data directory untouched. A successful check confirms that the settings load. Server administrators can open **DNS configuration → Test SMTP relay connection** for a domain routed through a relay. To run the same check from the command line, use `mailserver test-relay example.org --delivery-routes routes.json` with the service’s relay options. Omit the sender domain to test the default route. The command connects to the selected relay, negotiates TLS, authenticates when credentials are configured and sends QUIT. It allows 30 seconds for the exchange. A direct-MX route has no relay to test. Use a separate delivery test to confirm recipient acceptance.

Each recipient has its own delivery result. The queue dashboard shows the original acceptance time and, when recorded, the start of the latest delivery attempt. Existing queue entries gain an attempt timestamp on their next attempt. By default, temporary failures back off from 30 minutes to one hour, two hours and then four hours over a five-day retry window. Server administrators can change the initial delay, maximum delay and retry window under **Mail queue → Retry policy**. Existing scheduled times and deadlines are preserved. The next temporary failure uses the current delays. New deliveries and manual retries receive the current retry window. Retrying a pending delivery immediately keeps its last temporary SMTP code and enhanced status available until another attempt finishes. Permanent or expired deliveries generate a local failure notice for the submitting account. The notice gives the original acceptance time and the last recorded attempt in its text and in the machine-readable Arrival-Date and Last-Attempt-Date fields. An unknown attempt time is omitted. It explains whether retries expired, preserves the last temporary SMTP reply and its enhanced status when recorded, and includes threading headers when the original contains a usable Message-ID. If storage quota prevents the notice from reaching the sender’s inbox, the queue shows when the notice can be retried. Administrators can distinguish a pending notice, a quota deferral and a notice already delivered to the local inbox. Server administrators can inspect entries, retry a pending or failed delivery, or cancel a pending one through the Core API. The audit log records the administrator and queue ID for each successful manual retry or cancellation. The same ID appears beside the recipient in the queue. A crash after remote acceptance and before the local result commit can cause a duplicate delivery.

Stop the process with Ctrl+C before running the offline storage check. The doctor command streams each message with a stored SHA-256 digest and compares its contents with the digest recorded at ingestion. The report counts earlier messages that pass file type and size checks but have no stored digest. When restoring a sealed snapshot, Blueberry Mail computes missing digests while copying those originals and records them after verifying the snapshot checksum. Subsequent checks can detect same-size damage to the restored files. These digests attest to the bytes in the snapshot. The command also checks each provisioned DKIM signing key against the public key saved for its domain. If a key is missing, unreadable or mismatched, it names the affected domain and exits with an error. Restore the matching private key from a verified backup.

```sh
./target/release/mailserver doctor --data-dir ./data
cargo test --workspace --locked
```

Use a private directory on a local filesystem. Keep the database, WAL, and message files together. The service identity needs exclusive write access. Newly created Unix data directories use mode 0700. On Windows, provision the data directory under a private ACL for the service account.

[Architecture and recovery](docs/foundation.md) · [Development phases](docs/roadmap.md)

For the first remote administrator, set `BLUEBERRY_MAIL_SETUP_TOKEN` under `services.mailserver.environment` in Compose to the output of `openssl rand -hex 32`. Recreate the container and enter the value at `/dashboard`. An empty value generates a token at startup. After setup you can remove the value and sign in with your administrator account.
