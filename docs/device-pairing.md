# Device pairing and the private gateway

Status: in progress. The remote types, key storage, device records, gateway and phone client exist (tasks 2 to 5 below), but no released app contains the last two. This design covers the first deliverable of M2 in [roadmap #3](https://github.com/sauravpanda/flare-desk/issues/3): a paired phone that can safely submit, watch, approve and cancel tasks on its laptop. It answers [#9](https://github.com/sauravpanda/flare-desk/issues/9) and the paired-laptop part of [#10](https://github.com/sauravpanda/flare-desk/issues/10). Offline queues, history sync and automatic routing ([#11](https://github.com/sauravpanda/flare-desk/issues/11)) come later and are only kept possible here.

## Question for the user

**Is it acceptable that the laptop's Tailscale name becomes public?** HTTPS on a tailnet puts the machine's full name into permanent public certificate logs. It can't be undone and needs the user's own Tailscale account, so nobody else should decide it. Recommended: yes, after renaming the machine to something neutral. The alternative is plain HTTP inside Tailscale's encrypted tunnel, which gives up the certificate check and #9's HTTPS requirement. Only task 1 and real-device use wait for the answer; tasks 2 to 8 don't.

Every other choice is made below, with its reasons, and can be changed in review.

## Summary

- The laptop's Rust host runs a small HTTP gateway on `127.0.0.1`. It does not exist until the user turns on pairing. The user publishes it to their tailnet with Tailscale Serve, which supplies HTTPS.
- Being on the tailnet grants nothing. Every request after pairing is signed by a key that only the paired phone holds, and the laptop stores only the public half.
- Pairing is a QR code on the laptop, a scan on the phone, and a confirmation on the laptop with a six-digit code to compare.
- The phone's Rust host makes the connections. Neither webview sees a key, and neither page's content security policy changes.
- The laptop stays the owner of its tasks. The phone holds a view, sends requests, and never runs or reassigns laptop work.
- A phone may approve one thing: creating a new note in a folder already shared on the laptop, after Face ID or the passcode, and only if the laptop allowed it.

Words used below: the **laptop** is the desktop app that owns the tasks, and the **phone** is the iOS app. Android is out of scope here. "Host" keeps its meaning from [task foundations](task-foundations.md): the Rust side of either app.

## What exists today

These facts about the current code shape the design.

- `desk_submit` takes a whole `Conversation` and a whole `Settings` from the caller, and `Store::save` replaces the stored conversation with it. That is fine for the app's own page. From a phone it would allow rewriting history, forging assistant or tool messages, and choosing the endpoint, model path and system prompt.
- `desk_snapshot` returns everything: all conversations, attachment text, absolute folder paths, the endpoint and model paths. It is polled every 150 ms.
- A host runs one task at a time and refuses a second. It has no queue.
- `tasks.idempotency_key` is unique, and resubmitting a key returns the existing task.
- An `Approval` already binds the device, tool, exact arguments and the target file's version in `binding`, and the executor checks it again before writing.
- Events carry a state and kind with a per-task sequence, but no text and no order across tasks.
- Closing the desktop window with no active task quits the app. While a task is active, closing minimizes it.
- When the iOS app leaves the foreground, it interrupts tasks owned by the phone.

## Threat model

### Who can reach the gateway

| Party                                                | Can they connect?                                                       | What stops them                                                                                                              |
| ---------------------------------------------------- | ----------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------- |
| The public internet                                  | No, unless the user turns on Tailscale Funnel                           | Desk never runs Funnel. The Serve port is one Funnel can't use, and requests without a Tailscale identity are refused        |
| The local network                                    | No                                                                      | The gateway binds to `127.0.0.1` only                                                                                        |
| Any device on the tailnet                            | Yes. A new tailnet's default policy lets every device reach every other | Request signatures. A narrower tailnet policy is recommended as a second layer                                               |
| Someone the laptop was shared with through Tailscale | Assume yes. Tailscale's docs don't exclude Serve ports                  | Request signatures and the recorded Tailscale login                                                                          |
| Any program on the laptop                            | Yes, over loopback                                                      | Request signatures. A program running as the user can already read Desk's database, so the gateway adds no new barrier there |
| A website open in the laptop's browser               | It can send requests to loopback                                        | `Host` must be the configured name, any `Origin` header is refused, there are no CORS headers, and requests need signatures  |

### Threats and responses

| Threat                                           | Response                                                                                                                                                                                                          | What remains                                                                                                                                  |
| ------------------------------------------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------- |
| **Lost phone, locked**                           | The device key is usable only while the phone is unlocked and can't leave it. The user revokes the phone on the laptop.                                                                                           | Nothing, short of defeating iOS.                                                                                                              |
| **Lost phone, unlocked**                         | Approving needs Face ID or the passcode every time. Revoking takes effect on the next request and closes open streams.                                                                                            | Until it is revoked, the finder can read laptop conversations, submit prompts, cancel tasks and ask about the folders allowed for this phone. |
| **Malicious device on the tailnet**              | It has no paired key. Pairing endpoints exist only while the pairing screen is open and need the secret in the QR code. Failed requests change nothing.                                                           | It can waste bandwidth and connection slots. The tailnet policy is the fix.                                                                   |
| **Someone photographs the QR code**              | The code works once, for five minutes. The laptop must confirm, and the six-digit codes won't match the user's phone.                                                                                             | A user who confirms without comparing.                                                                                                        |
| **Another machine answers at the laptop's name** | The QR code carries the laptop's public key. The phone checks a signed greeting before sending anything else, and shows "This is not the laptop you paired with".                                                 | See "Trust in Tailscale" below.                                                                                                               |
| **Replayed request**                             | Each signature covers the method, path, body, time and a single-use nonce. Side effects are also idempotent by operation ID.                                                                                      | None known.                                                                                                                                   |
| **Compromised phone webview**                    | It can call only the narrow `companion_*` commands. It never gets a key, can't choose an address outside a pairing code, and can't approve: the phone's host writes the question before Face ID and iOS draws it. | It can read what the phone can view, and submit or cancel. It can show false text around a true prompt.                                       |
| **Compromised laptop webview**                   | Confirming a phone or widening its permissions uses a dialog the host opens, not a page button.                                                                                                                   | It can already submit and approve locally. Pairing doesn't change that.                                                                       |
| **Hostile page or file content**                 | It reaches the model as data, as today. Nothing in a message, file or page is parsed as an address, permission or approval. Each view the phone renders is bounded, and links in it open only on a tap.           | A model misled by a file can still propose a bad note. The approval shows the full text.                                                      |
| **Copied laptop database**                       | It holds only the phones' public keys.                                                                                                                                                                            | The history itself, which is not encrypted at rest today.                                                                                     |

### Trust in Tailscale

Tailscale's control plane, and an administrator of the tailnet, decide which machine a name points to, and the certificate follows the name. A party with that power could sit between the phone and the laptop and read the traffic. It still could not forge a request, because each one is signed for one laptop. Hiding content from that party would need a second encryption layer inside HTTPS. This design does not include one; see [Alternatives](#alternatives-considered).

HTTPS on a tailnet has one public side effect. Certificates come from Let's Encrypt, so the machine's full name appears in public Certificate Transparency logs and can't be removed ([Tailscale HTTPS](https://tailscale.com/docs/how-to/set-up-https-certificates)). The setup screen says so before the user turns it on.

## Identities and secrets

| Secret                 | What it is        | Where it lives                                                                                           | Who sees it                                          |
| ---------------------- | ----------------- | -------------------------------------------------------------------------------------------------------- | ---------------------------------------------------- |
| Phone **device key**   | P-256 signing key | Secure Enclave, `WhenUnlockedThisDeviceOnly`                                                             | Never leaves the chip. The laptop has the public key |
| Phone **approval key** | P-256 signing key | Secure Enclave, only on a phone with a passcode, plus user presence for each use                         | As above                                             |
| Laptop **host key**    | P-256 signing key | macOS login keychain. Windows Credential Manager and the Linux Secret Service through the same interface | The phone has the public key                         |
| **Pairing secret**     | 32 random bytes   | Laptop memory only, for five minutes, and the QR code                                                    | The phone, once                                      |

No secret goes into SQLite, settings, exports, diagnostics or logs. Public keys, device names and last-seen times go into SQLite.

**Why P-256.** It is the only curve the Secure Enclave supports ([Apple](https://developer.apple.com/documentation/security/protecting-keys-with-the-secure-enclave)). `ring`, already in `Cargo.lock` through `rustls`, verifies its signatures and can hold the laptop's key, so no new cryptography library is needed.

**Phone.** `security-framework` 3.7 builds for iOS and exposes Secure Enclave key generation. Its `GenerateKeyOptions` leaves out the private key's attributes on iOS, so the key would be neither stored nor tied to an unlocked phone. `keys.rs` therefore builds that request itself. There is no fallback on a real iPhone: if the Secure Enclave can't make a key, pairing fails and says so. Items marked `ThisDeviceOnly` do not migrate to a new phone, so a restored backup can't impersonate the old one; it has to pair again. Apple's pages don't say whether keychain items outlive an app deletion, so the first launch with an empty database deletes any leftover companion keys. Apple also doesn't document Secure Enclave support in the Simulator, so Simulator builds use a software key and say so in the interface.

**Laptop.** macOS has two keychains. The newer data protection keychain needs entitlements authorized by a provisioning profile ([TN3137](https://developer.apple.com/documentation/technotes/tn3137-on-mac-keychains)). Desk has no signed release yet, so it uses the login keychain now and moves when signing exists. The key is read once per run, so greetings to strangers don't each become a keychain request. The keychain item is named after the app's identifier, which keeps a test copy of the app apart from the installed one. If the host key is missing or unreadable, the gateway stays off and says why. It never silently makes a new identity, because that would look like an impostor to every phone.

A `KeyStore` trait hides these behind three implementations: platform, software (Simulator and debug), and in-memory (tests). The software one does not exist in a release build for a real device, so nothing can select it. The store can also list its keys by name. At start, before a pairing can begin, the phone deletes its keys that no record of a laptop names, which a pairing or rotation that was cut short leaves behind. It deletes nothing if the records can't be read. Creating a key is a separate call that fails if one is there, and a store that can't ask for Face ID or the passcode refuses to hold an approval key.

## Pairing ceremony

### Before pairing: publishing the gateway

Settings → **Phones** on the laptop has a short setup. Desk does not run Tailscale commands itself in this version.

1. **Set up phone access.** Desk looks for a free port, starting at 47615, and says so if it has to use another.
2. **Run one command,** shown with a copy button: `tailscale serve --bg --https=7443 http://127.0.0.1:47615`. The target is an address and not `localhost`, which can also mean `[::1]`: the gateway doesn't listen there, so another account's program on the laptop could, and would then receive the phones' traffic. The mapping survives restarts until turned off with `tailscale serve --https=7443 off`. Tailscale's own prompt handles enabling HTTPS for the tailnet.
3. **Paste the address** Tailscale prints, such as `https://studio.yak-bebop.ts.net:7443`, and turn phone access on. The gateway starts only now, because it refuses every request that doesn't name this address. The host accepts only `https`, a name ending in `.ts.net`, and no user name, path or query.

Port 7443 is deliberate. Funnel, Tailscale's public option, can listen only on 443, 8443 and 10000 ([Funnel](https://tailscale.com/docs/features/tailscale-funnel)), so this mapping can't be made public by a mistyped command. App Store and Standalone builds of Tailscale for Mac can both share a port this way ([Serve](https://tailscale.com/docs/features/tailscale-serve)).

### The steps

| Step | Laptop                                                                                                                                                       | Phone                                                                                                       |
| ---- | ------------------------------------------------------------------------------------------------------------------------------------------------------------ | ----------------------------------------------------------------------------------------------------------- |
| 1    | The user presses **Pair a phone**. The host makes a pairing ID and secret, and shows a QR code with a five-minute countdown.                                 |                                                                                                             |
| 2    |                                                                                                                                                              | The user opens **My laptop → Pair** and scans it inside the app, or pastes the same code as text.           |
| 3    |                                                                                                                                                              | The host checks the laptop's signed greeting against the key in the code, then creates its device key.      |
| 4    | The host checks the proof and marks the code used.                                                                                                           | It sends its public key, its name, and an HMAC made with the pairing secret. The secret itself is not sent. |
| 5    | A native dialog shows the phone's name, its Tailscale login and a six-digit code: "Does your phone show 482 913?"                                            | The same six digits, and "Confirm on your laptop".                                                          |
| 6    | The user allows or refuses, and only the "Allow" button allows. Return presses "Don't Allow". Esc, the close button and a dialog the system ends all refuse. | It polls until the answer, then shows the laptop's task list, or "Your laptop said no".                     |

The code holds a format version, the address, the host's ID and public key, the pairing ID and the secret. It is plain JSON, the same in the QR code and as pasted text, and the phone refuses a format version it doesn't know. The six digits come from a hash of both public keys, the pairing ID and nonces from both sides. They reveal the case where someone else used the code first.

The laptop signs its reply in step 4 over the phone's key and both nonces, and the phone checks it before showing any digits. Without that, someone who had photographed the code and controlled the connection could pair a key of their own, then try nonces until the phone showed the laptop's digits.

Rules:

- There is one pairing at a time, held in memory. Quitting, closing the screen, or five wrong proofs ends it. A proof counts only if it names the pairing's ID, which is in the QR code, so a stranger can't end a pairing by guessing.
- The phone chooses its own ID and may repeat step 4 if the reply is lost. It gets the same reply, and the laptop asks once.
- Once a phone has used the code, the user has two minutes to answer. Both times are measured so that setting the laptop's clock can't extend them.
- If the last paired phone is removed while another is being paired, phone access stays on for that pairing and turns off if it ends without a phone. If the app ends during that pairing, phone access turns off at the next start.
- Nothing in the ceremony names the laptop. The phone calls it by the first part of its address, such as "studio", which is only a label on the phone.
- The device row is written only after the laptop confirms.
- Scanning uses Tauri's barcode scanner plugin, which needs `NSCameraUsageDescription`. Desk does not register a link scheme for pairing: iOS lets another app claim the same custom scheme, and the link would carry the secret.
- A phone can pair with several laptops in the data model. The first interface shows one, and refuses a code from another laptop until the first is forgotten, so no pairing is out of sight.
- The camera is drawn behind the page, which becomes see-through except for a label and **Cancel**. The plugin's own full-screen view has no way to cancel.

### Pairing again

A phone that pairs again gets a new key and a new entry. Once that is saved, it asks the laptop with the old key to remove the old entry, and then deletes the old key. If the laptop can't be told, the phone says that the old entry has to be removed there. A request that is still unanswered moves to the new pairing.

If the laptop no longer knows the pairing when the phone asks for the result, it may have been restarted after the user allowed it. The phone then asks for the task list with its new key. If the laptop accepts that, the pairing is complete.

### Rotation

- **Phone key.** "Renew this phone's key" creates a second key and sends its public half, signed by both keys. The laptop swaps them in one transaction. The phone keeps both until it gets an answer, so a lost reply can't lock it out.
  - The body of `POST /v1/device/keys` is `{publicKey, proof}`. The current key signs the request, and the new key signs `proof` over the host ID, the device ID and itself.
  - The answer is `{publicKey, signature}`. The laptop signs it over the host ID, the device ID, the request's nonce and the new key, and the phone keeps its old key until it has checked that. The laptop signs before it swaps, so one that can't sign changes nothing.
  - Before it asks, the phone saves the new key's name next to the old one's. After a lost reply it sends the same new key again, signed with the old key, and if that is `unauthorized`, with the new one. For as long as the new key is current, the laptop answers that repeat with a signature and changes nothing. The phone never offers another key in the meantime, so a request that arrives late can only lead to a key it has.
  - Until that answer, the phone asks about the key again with each refresh and before each message or stop. That needs no word from the user, because the laptop answers a repeat the same way and changes nothing. Reading tries the other key after `unauthorized`, and only when neither works does the phone say that it has to pair again. Forgetting the laptop, or pairing again, tries to leave with both keys and deletes both.
  - A request counts only while the key that signed it is the phone's. Its key is compared again under the store lock with every read and change. So what the old key asked for does nothing after the swap, and streams it opened close.
- **Laptop key.** "Reset phone access" makes a new host key under a new name, revokes every phone and turns phone access off, all in one transaction, and then deletes the old key. If that is cut short, the next start deletes the laptop's other keys, but only after it has found the recorded one. Each phone has to pair again. It can't check a `revoked` answer that the new key signed, so it deletes nothing by itself and its user removes the laptop there. The reset is also the way out when the key is missing. This is for a laptop that may have been copied, and for one whose data was restored from a backup: the restored database again lists phones that were removed since the backup. The guide for users should say so.
- **Address.** The user can edit the address on the phone when the laptop or tailnet is renamed. The phone accepts it only if the machine there proves it holds the pinned host key, so changing the address needs no new pairing.

- **Approval key.** Setting it up and replacing it work the same way, and neither can happen without the user at the laptop. See "Setting up approving".

There is no scheduled rotation. The keys can't be exported, so a timer would add failure cases without removing a known risk.

### Revocation

On the laptop, **Remove** sets `revokedAt` on the device row. The row is kept, as a revoked folder grant is, so the activity record stays explainable. From that commit:

- new requests from the phone get `403 revoked`, signed by the laptop, and its open streams close;
- an approval it already sent, and the laptop already committed, finishes;
- its running tasks continue, because the laptop owns them. The dialog offers "Also stop the task this phone started".

The laptop signs `revoked` over the host ID, the device ID and the nonce of the request it refuses, and says it only to a phone whose own signature is good. The phone deletes nothing without that signature. `unauthorized` is never signed and proves nothing: it is also the answer for a removed phone's message or new key, whose body isn't read. Removing the last phone turns phone access off, so that phone gets no answer at all until access is on again.

When the phone learns it was revoked, it deletes its keys and the views it holds, and offers to pair again. "Forget this laptop" on the phone does the same and also asks the laptop to revoke it. The phone tries once and briefly, and deletes its own part in any case. It then says whether the laptop was told, was not, or may have been: a lost answer doesn't prove that the laptop still lists the phone.

## The gateway

### Where it runs

It is a new module, `src-tauri/src/gateway.rs`, in the desktop host's process. It is an `axum` server bound to `127.0.0.1` that calls `Arc<Host>` directly. It starts only when phone access is on, and stops when the last phone is removed or access is turned off. Phone builds don't include it, and the Chrome extension is unaffected.

It works only while Flare Desk is open and the laptop is awake.

### Checks on each request

In this order, so that the cheap checks run first:

1. The connection and size limits below.
2. `Host` equals the configured name, and there is no `Origin` header.
3. `Tailscale-User-Login` is present. Serve removes any copy the client sent and adds its own, but leaves it out for Funnel traffic and for tagged devices ([Serve](https://tailscale.com/docs/features/tailscale-serve)). So this refuses Funnel, and a tagged phone can't pair.
4. The device ID is known, and the signature is valid for its key.
5. The device isn't revoked, and its login matches the one recorded at pairing.
6. The time is within 60 seconds of the gateway's clock and not before this run of the gateway, and the nonce is new.
7. The device has the capability this endpoint needs.

Only submitting and rotation take a signed body, and any other signed request that has one is refused without reading it. The signature covers the body, so it can be checked only once all of it is there. Anyone may know a phone's ID, so a body is read only if the ID belongs to a phone that is paired now and has the request's Tailscale login. Anyone else gets `unauthorized`, which doesn't say whether the phone was removed. At most two bodies are read at once for one ID. A third cuts off the one that has been arriving the longest, but none before it has had two seconds.

A removed phone can share its Tailscale login with good ones. When the requests of one paired login use up its places, a new one cuts off that login's oldest unfinished request: a greeting first, and a message only if there is no greeting and it has had its two seconds.

The signature is checked without holding the store, which the laptop's window needs too. So each read or change asks again, under the same lock, whether phone access is on and the phone may still do this. A nonce is used up even when the rate limit then refuses the request, so a copy can't succeed after the phone was told that it failed.

A local program can forge the login header, so it counts only as an extra reason to refuse, never as proof.

### Request signature

```
Authorization: FlareDesk device="<id>", ts="<ms>", nonce="<16 random bytes>", sig="<ECDSA P-256>"

signed text, one field per line:
flare-desk-request-v1
<host id>
<device id>
<METHOD>
<path and query>
<SHA-256 of the body, hex>
<ts>
<nonce>
```

The laptop's greeting is signed the same way, over its own first line (`flare-desk-hello-v1`), the phone's nonce, the address, the host ID, the time, the app version and the lowest and highest protocol version, so neither signature can pass for the other and nothing in the greeting can be altered on the way. The host ID stops a request for one laptop working on another. Nonces are kept in memory for as long as their request's time is acceptable. The nonce is recorded only after the signature passes, so strangers can't fill the table. A replay is recognized by its nonce, never by comparing signatures: anyone can turn an ECDSA signature into a second valid one for the same text.

**The gateway's clock.** The time in these requests is the gateway's own, which the phone learns from the signed greeting. It starts from the laptop's clock and then only moves forward, so setting the laptop's clock can't lock phones out or make an old request good again. The store holds a time up to ten minutes ahead that no run has reached, and the next run starts there or later. So it can differ from the time of day. It counts the time the laptop sleeps, because the phone's clock does too. The phone uses it only for signing, and asks for a new greeting when it gets `clock-skew`. A signed request that was refused as from the future is remembered, so it can't be used when its time comes. If time can't be reserved, the phone gets `unavailable`, because a new greeting wouldn't help.

The phone asks for a new greeting before every request, one greeting at a time and not once per session. This notices soon when the name starts to lead to another machine, but it is no guarantee for the request that follows: that is a separate connection, which could lead elsewhere. The request's signature protects it there. An error in place of a greeting comes from nobody in particular and means only that the laptop wasn't reached. If the laptop is too busy to greet, or closes the connection without an answer, the phone asks up to three times, with short pauses of random length.

A phone that sleeps between the greeting and its request gets `clock-skew`. It then gets a new greeting and repeats the request once if it only reads. It never repeats one that changes something: the laptop has said no, and the user decides. When signing, the phone adds at most 10 seconds to the time in the greeting, so a signed request is useless soon after, however long it was held up.

**Everything the laptop answers after the greeting is protected only by HTTPS.** Whoever can end HTTPS at the laptop's name (see "Trust in Tailscale") can read those answers and forge them. Such a party could:

- tell the phone that it was removed, so that it deletes its key and views. Pairing again then leaves the old entry on the laptop, and five of those fill its list until the user removes some;
- show a false text or state for a task;
- refuse a request in the laptop's name, so that the phone clears its record of an unanswered one.

It could not make the laptop do anything. Tasks 9 and 10 add what is needed before more depends on these answers.

### Endpoints, version 1

| Endpoint                          | Needs             | Maps to                                                                                  |
| --------------------------------- | ----------------- | ---------------------------------------------------------------------------------------- |
| `POST /v1/hello`                  | no key            | The laptop signs the phone's nonce, and returns its time, app version and protocol range |
| `POST /v1/pairings/{id}`          | HMAC              | Step 4 of pairing. Exists only while a code is showing                                   |
| `GET /v1/pairings/{id}`           | device key        | Step 6: waiting, allowed, refused or expired                                             |
| `GET /v1/tasks?before=`           | `view`            | A page of up to 50 task summaries, newest first, and whether the laptop is busy          |
| `GET /v1/tasks/{id}`              | `view`            | The task and its conversation as a `RemoteTask`                                          |
| `GET /v1/tasks/{id}/stream`       | `view`            | The same, live. See below                                                                |
| `GET /v1/folders`                 | `view`            | The folders allowed for this phone: an ID and a label each                               |
| `POST /v1/tasks`                  | `view`, `submit`  | `Host::submit_remote`, then the task as it now is                                        |
| `POST /v1/tasks/{id}/cancel`      | `view`, `cancel`  | `Host::cancel`, then the task as it now is                                               |
| `GET /v1/operations/{id}`         | `view`, `submit`  | "Did my request arrive?" Returns the task, 404, or `410 deleted`                         |
| `POST /v1/approvals/{id}/approve` | `view`, `approve` | `Host::approve_remote`, then the task as it now is. An exact repeat needs only `view`    |
| `POST /v1/approvals/{id}/deny`    | `view`, `cancel`  | `Host::deny_remote`, then the task as it now is                                          |
| `POST /v1/device/keys`            | device key        | Rotation                                                                                 |
| `POST /v1/device/approval-key`    | `view`            | Offers an approval key, see "Setting up approving"                                       |
| `GET /v1/device/approval-key`     | `view`            | Whether that key waits, counts or was refused                                            |
| `DELETE /v1/device`               | device key        | The phone revokes itself                                                                 |

There is no endpoint for settings, models, files, folders to share, deletion, export or other phones. Unknown paths and methods get an empty 404.

### What the phone receives

`src-tauri/src/remote.rs` defines separate types. A `Snapshot`, `Task` or `Settings` is never serialized to the phone, so a field added to them later can't leak by default.

- **Task:** ID, conversation ID, state, sequence, error, cancellation, `needsReview`, model name, folder label, and the name of the phone that asked for it. No name means the laptop.
- **Messages:** user and assistant text in full. A tool result has its name, whether it failed and its `sources`, but **not its content**. Contents reach the phone only as far as an answer repeats them, see "Reading a folder for a phone". An answer that read nothing carries the name of the file the user asked about (`unreadFile`), one whose model wasn't given earlier contents says so (`withheld`), and so does one that stopped at its length limit (`cutOff`). What the app itself did or wrote is a `host-note`, not a reply: its note to the model, "Save as note", and a file it read because the user named it, with the file's path in the folder but not its content. A page attachment has its title and address only. A message doesn't say yet which device it was written on, so the phone calls every user message "You", also one from another phone. Only the task has that, as `requestedBy`.
- **Approval:** everything the laptop's card shows, including the full note, plus whether this phone may decide it and, if not, why.
- **Left out:** absolute paths, grant roots, the endpoint, model paths and the system prompt.

### Submitting

```
{ operationId, conversationId | null, after: <last message id> | null, text, folderId | null }
```

`Host::submit_remote` takes the host's locks in the same order as `submit`, reads the stored conversation, appends one user message, and uses the laptop's own settings, except for the system prompt (see "What the model gets"). The phone can't send history, settings or a model choice. If the conversation's last message isn't `after`, the laptop returns `409 conversation-changed` with the conversation as it is now, in a `task` field beside the code, and nothing runs. A conversation deleted on the laptop answers `410 deleted`. The checks for a busy host, budgets, waiting approvals and folder grants are shared with `submit`, so the two can't drift apart.

Text is capped at 32 KiB. `folderId` is accepted only for a folder that the user allowed for this phone, and for this message only. Every other ID answers `forbidden`, whether that folder is unknown, not shared any more, moved or not allowed, so a phone can't find out what else is shared. A laptop whose model can't use tools answers `409 folders-unavailable`, without naming the model.

A busy laptop answers `409 busy`, and so does one where the conversation waits for the user's answer. A conversation that is too long for the model's input answers `413 too-large`. The gateway doesn't queue, and a refused request is never started later.

### What the model gets

The phone reads the whole answer, so it could ask the model to repeat anything the model was given. A task from a phone therefore gets only what the phone may see. The host applies this in `Host::step`, before either runtime builds its prompt:

- **Left out:** tool results, the calls that go with them (a call can hold a whole note), the text of attached pages, and the user's own system prompt, which the default one replaces.
- **Kept:** the user's and the assistant's text, and the title and address of attached pages.
- **The model is told** that earlier contents aren't available and that it must not guess. A small model may still invent them, so the host also marks the answer, and the phone can say so (`withheld` on the message).

Who wrote the question decides, not the conversation. A question typed on the laptop gets everything again, also right after one from a phone.

**Retry** on the laptop runs the same words again, so it keeps the phone's limits. Otherwise a phone could ask for a file, stop the task and wait for one ordinary click, which would also bring the folder that is shared at that moment. The host records the phone on the message (`Message.phone`) and on the task that it is `limited`. A new task is limited if a phone wrote its question or if it retries a limited task, and then the host drops the folder that the page sent. The page isn't believed about who wrote a message. A retry isn't the phone's operation: it has no `remote`, and the operation still leads to the first task. The laptop says under such a message who sent it and that retrying it doesn't use the user's files.

The laptop shows the phone's name in place of "You" on what it sent. A phone's text stays in the conversation, so it can still try to steer the answer to a later question that is typed on the laptop, which gets everything. The label is there so that the user can see whose words those are. The host never counts them as the user's own when it decides whether a note was dictated or asked for.

An export forgets which phone wrote a message but keeps that one did, so the limits also hold where the history is restored.

This doesn't hide what an earlier answer already said. If an answer quotes a file, a page or the system prompt, every phone with `view` can read that, and the model gets it too. Asking on the laptop after a phone's message can add such an answer.

### Reading a folder for a phone

A phone gets no file contents except what an answer says about a folder that the user allowed for that phone.

**The user allows one folder for one phone**, in a dialog on the laptop that names both, with the folder's whole path. It says that subfolders are included, that it lasts until the user stops it, that answers can quote the files, that all paired phones can read those answers, also ones paired later, and that no Face ID is asked. Sharing a folder allows it for no phone. The permission belongs to one act of sharing: a folder that is shared again has to be allowed again. Taking it away needs no question. The list is `Device.folders`. `Store::folders_of` says what a phone may ask about, and `Store::has_lost_folder` whether a running task may go on.

**For no phone:** the home folder, a folder that contains it, `~/Library` and everything in it, a hidden folder or one inside a hidden folder, and a path that doesn't look like what it is. They can still be shared for use on the laptop. The first three are compared by device and inode and not only by path, because macOS has everything in `/Users` in `/System/Volumes/Data/Users` too. iCloud Drive and other cloud storage are in `~/Library`, so a phone can't have a folder in them.

**What the task can do.** It lists, searches and reads in that folder, with the tool budget and the path checks of any other task. `write_note` isn't offered, and is refused if the model calls it anyway. Hidden files are never opened, and neither the phone nor the model learns that one exists: the answer is the same as for a file that isn't there. That goes for every path that has a hidden name in it or leads through a link to a hidden place or out of the folder, also if it leads back in. "Hidden" means that a name starts with a dot. A file that is hidden only by the Finder's flag counts as any other. So does a hard link: it is a file in the folder, wherever else the same file has a name. If the message names one file, the app opens it as it does for the laptop, and the model then has no tools. Of all the names in a message, the app looks for the first eight. File work ends when its time is up. What such a task reads doesn't count as read for a later note on the laptop.

**What the model gets** is the same as above, and what this task itself has read. Contents from earlier messages stay out, also from the same folder: a stored result doesn't say which folder it came from. So a follow-up question reads the file again. That goes for a file that the app opened too: on the laptop the next question can keep its text, but a phone's next message can't.

**When the permission ends** during a task, because the folder, the sharing or the phone was taken away, the host stops the model at once, also when it says nothing. The permission is checked under the lock that every step is stored under, so nothing said or read after the change is stored. One line that says the answer was stopped takes the place of all that the model said for this message, also before a call. The names of the files that were read for it go too. From the moment of the change no phone gets any of it. That goes for `cutOff` too. If the app ends before that, the next start does the same. A finished answer stays in the conversation, as one written on the laptop does.

**On the phone.** The phone asks for `GET /v1/folders` when a message box appears, when the laptop is reached again, after a `forbidden` for a message with a folder, and every ten seconds while it has none. It keeps the list in memory only, shows at most 100 folders and 300 characters of a name, and replaces characters that can't be seen. The user picks one below the message box. The choice counts for one message and is then gone; it stays if nothing was sent. The app sends only an ID from its own list. A choice that isn't listed any more blocks sending until the user picks again. A message without an answer keeps its folder, so sending it again asks for the same one. An older laptop answers the unknown path with an empty 404, and then the phone shows no choice and no error.

A phone that has lost its connection keeps showing what it had, marked as not current, until it reaches the laptop again. The laptop can't take that back.

**What remains.** Whoever can use the phone's device key can ask about the allowed folders. A file can contain instructions to the model, which can lead to a wrong answer or to a quote from the same folder. A shared folder on a network volume that hangs can block the whole app (see the release gate).

**Left out:** proposing notes, sharing a folder or browsing its files from the phone, several folders in one task, and using the folder when the message is retried on the laptop.

### Idempotency

| Request         | What makes a repeat safe                                                                                                                                                                                                                                                                                                                |
| --------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Submit          | `idempotencyKey` becomes `remote:<operationId>`, which is already unique. The task also stores the phone and a hash of the request, and the same ID with other contents gets `409 operation-mismatch`                                                                                                                                   |
| Cancel          | Cancelling a finished or cancelling task changes nothing                                                                                                                                                                                                                                                                                |
| Approve or deny | The approval stores the deciding device and operation in the same commit as the decision. A repeat from the same phone, with the same operation, the same answer and the same binding, returns the current task. A repeated approval is checked for its signature too, which may be a new one; anything else gets `409 already-decided` |

The phone's own ID isn't part of the key. A phone that pairs again gets a new ID, and must still find what it sent before, or sending it again would start a second task. The laptop doesn't know that it is the same phone, since its key is new too, and doesn't have to. Asking about an operation takes the `view` and `submit` rights, and every phone with `view` can already read every task, whoever asked for it. An operation's ID is random and no answer contains it, so another phone has none to ask about. If two phones did send the same ID, the second would get the task it can already read if the contents are the same, and `409 operation-mismatch` if they aren't. If tasks are ever hidden from some phones, this lookup must hide them too.

A message's time is checked again under the lock that its task is stored under. The same lock is held to answer `GET /v1/operations/{id}`, so once a message is over 60 seconds old by the gateway's clock, that answer is final. If something fails after the task was stored, the laptop answers `503 unavailable`. Every other error means that this request stored nothing, though after `replayed` its copy may have.

Deleting a conversation on the laptop also records the deletion for every message a phone sent to it, in the same transaction. So asking about such a message answers `410 deleted`, and not `404`, which would mean that it never arrived.

A new conversation's ID is made from the operation's key. So if the user deletes the conversation before the phone learns that its message arrived, sending it again meets the record of that deletion and gets `410 deleted`, not a second task.

The phone saves an unanswered operation before sending it. If the app dies, on reopening it asks `GET /v1/operations/{id}` and shows either the task or "Not sent. Send again?" It never resends on its own, so an old request can't start by surprise.

Only the answer to that question settles a message: the task, `404` once the request can't arrive any more, or `410`, after which the phone doesn't offer to send it again. If the user chooses not to send it, its text goes back into the message box, unless something newer is there. A refusal of the message itself settles it only the first time it is sent. After a lost answer, a refusal says nothing about the earlier copy, and a refused question leaves everything open.

A cancel is kept the same way, and the phone asks for the task to learn what became of it. One request can be unanswered at a time; another waits until it is settled. So while the phone checks on a message, it can't ask to stop a task. **Stop checking** ends that early, and says that the message may still arrive. Only a clear refusal, or the task's own state, settles one. If the task is too long for the phone, its entry in the list is enough. A lost or unreadable answer, a server error and `replayed` do not: the last means that a copy of the request may have been carried out. While a request that got no answer could still arrive, for 75 seconds by the laptop's clock, the phone says that it is checking. Only then does it ask once more and say "Not sent". The one exception to resending is step 4 of pairing, which the laptop answers the same way each time.

Losing the connection never cancels a laptop task.

### Streaming and reconnecting

The stream is server-sent events. `Store` gains a change counter, bumped after each commit, so the gateway waits for changes and doesn't poll the database.

- The first event is always the whole `RemoteTask`. Later events add text to one message at a byte offset, or replace the task when its state changes.
- Events of one stream arrive in order, and the phone applies each to what it shows. It reconnects if an offset doesn't match. Each carries the task's `sequence`, but the phone can't use it to drop an event: a later task in the same conversation, or a folder that is no longer shared, changes the view without moving it.
- Updates are merged to at most four a second. A heartbeat goes out every 15 seconds; after 40 seconds of silence the phone treats the laptop as unreachable.
- A stream ends after ten minutes, or at once on revocation. Reconnecting takes a newly signed request.

Reconnecting therefore needs no event replay or cursor: it is the same as opening. Cursors across all tasks belong to #11.

Tailscale's documentation doesn't say how Serve treats long responses, so task 1 below tests that first. If Serve buffers them, the fallback is a long poll, `GET /v1/tasks/{id}?after=<sequence>`, with the same payloads.

When iOS suspends the app, the stream drops. On return the phone sends hello, reloads the list and reopens the stream. There are no push notifications in this version.

### Limits

| Limit                  | Value                                                                                                                                                                                               |
| ---------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Request body           | 4 KiB for a greeting or a pairing request, within 1.5 seconds. 64 KiB for submitting, within 10 seconds and 2 at once for one phone. None elsewhere                                                 |
| Headers                | 16 KiB, read within 5 seconds                                                                                                                                                                       |
| Connections            | 32 in total, one request each. 20 may be unverified: silent, still sending, or without a valid signature. The other 12 are for signed requests, at most 6 for one phone                             |
| Requests being checked | 8 at once for the login of a paired phone, 4 for another login, 9 for all other logins together, 17 in all. So some places are always free for a connection that hasn't been read yet               |
| Greetings              | 8 at once for logins of paired phones, 6 of them for one login. That lets two phones start a refresh, a stream and a cancel at once, with a greeting before each. 4 for all others, 2 for one login |
| Pairing requests       | 4 at once, 2 for one login, and only for a code that is showing                                                                                                                                     |
| Requests per phone     | 10 a second, with bursts to 30                                                                                                                                                                      |
| Streams per phone      | 2. A third replaces the oldest, which may be a lost connection                                                                                                                                      |
| Paired phones          | 5                                                                                                                                                                                                   |
| Pairing code           | One use, 5 minutes, 5 wrong proofs                                                                                                                                                                  |

Failures from strangers never lock out a paired phone. When a limit on silent or slow senders is reached, the one that has been stalling the longest is cut off to make room, because a real request arrives within moments. If all of them are newer than a few milliseconds, a new connection waits until one isn't. The gateway never drops a connection it hasn't read because it is busy. Telling paired logins from others doesn't wait for the store.

The phone has limits of its own: 4 KiB for a greeting, an error or a pairing answer, 1 MiB for a page of tasks, and 16 MiB for a task or for what one stream sends. It waits 10 seconds for a greeting, because other requests wait behind it, 30 seconds for an answer and 11 minutes for a stream to end. After a lost connection it tries again after 1 second, then more slowly, up to every 30 seconds.

Errors are `{ code, message }` with a fixed list of codes. The gateway writes no logs today. If it ever does, they may hold the endpoint, code, device ID and duration, and never bodies, headers, keys, pairing codes or titles. The diagnostic report adds only whether phone access is on and how many phones are paired.

### Versions

The path carries the major version. `hello` returns the protocol range the laptop supports, and the phone picks the highest it shares. With none in common, the phone names the app that needs updating and sends nothing else. Unknown fields are ignored. An unknown task state or approval kind is shown as "Open on your laptop", with no buttons.

### Tailnet policy

This is optional and documented in the setup guide. A new tailnet lets every device reach every other. A grant can limit the port to the user's own devices:

```json
{
  "grants": [
    {
      "src": ["autogroup:member"],
      "dst": ["autogroup:self"],
      "ip": ["tcp:7443"]
    }
  ]
}
```

It has an effect only once the default allow-all rule is removed, which affects everything else on the tailnet. The guide must explain that and must not offer it as a paste-in fix.

## What a phone may do

Each paired phone has a set of capabilities, kept on its row and checked on the laptop.

| Capability | Allows                                       | Default                               |
| ---------- | -------------------------------------------- | ------------------------------------- |
| `view`     | List and watch tasks and their conversations | On                                    |
| `submit`   | Start a task                                 | On                                    |
| `cancel`   | Stop a task, or deny an approval             | On                                    |
| `approve`  | Approve the kind of action below             | Off. Set up from the phone, see below |

A capability is widened only on the laptop, through a native dialog. So is the list of folders that a phone may ask about, which is not a capability but names each folder.

Every dialog about phones has the same three buttons. A system dialog has no more than that, and `tauri-plugin-dialog` reports one that was closed without a press as its third button. That place must therefore always refuse, and so must the first, which Return presses. That leaves one button that can allow something, and one question per dialog. "Allow" is in the same place each time. So only one dialog is open at a time, whatever it is about, with a pause of 1.5 seconds after each, and a double click can't press two. A pairing waits for its turn. A question that the page asks for is refused while another is open. The dialogs are attached to Desk's window. Without a window, macOS shows them from another process, and they stay on the screen after Desk has quit.

### Setting up approving

Pairing doesn't ask about approving. The user starts it on the phone, and the laptop stores the right to approve and the phone's approval key together, or neither. A right without a key would let whoever holds the phone's device key bring the first key to arrive.

1. The phone makes its approval key and sends `POST /v1/device/approval-key` with `{publicKey, proof}`. The device key signs the request, and the approval key signs `proof` over the host ID, the device ID and itself, under a purpose of its own. Any paired phone may send this, because it gives no rights.
2. The laptop keeps the key in memory for five minutes and picks a random challenge **after** it has the key. It answers with `{state, publicKey, challenge, allowedKey, signature}`, signed over those fields, the host ID, the device ID and the request's nonce.
3. The phone checks the signature and that the key is its own, and shows six digits. They come from a hash of the host ID, the device ID, the approval key, the challenge and the laptop's public key.
4. In Settings → Phones, the laptop says that this phone asks to approve notes. The user chooses **Compare numbers…**, and the system dialog shows the same six digits, the phone's name, its Tailscale login and when it was paired. The page can open this dialog, but never sees the digits or gives the answer. A phone can't make it appear.
5. Only **Allow** stores the right and the key that these digits belong to. If the question took longer than five minutes, or the phone was removed or changed its device key meanwhile, nothing is stored. When the phone has an approval key that counts already, the dialog says that a yes replaces it.
6. The phone asks `GET /v1/device/approval-key` how it went. The state is `none`, `waiting`, `allowed` or `refused`, in the same signed form. `allowedKey` is the key that counts now, whatever became of the last request. Without one, the phone can delete a key that counted before.

While a key waits, another one from the same phone is refused with `409 key-waiting` and doesn't take its place. Only the user on the laptop or the end of the five minutes frees the place: with a no in the dialog, with **Stop approving**, or with **Dismiss** for a request that has ended. Nothing the phone sends does. So nobody can try keys or challenges until the digits fit, and a key that is offered while the dialog is open is never the one that gets stored. The same key again gets the same answer while it waits.

If the phone's device key changes, the waiting key can't be allowed any more, also if the old device key comes back. It still keeps its place until its time is up, and every offer gets `key-waiting`, the same key included. Otherwise whoever has the device key could switch between two of them and get a new challenge each time, until the digits are the ones on the real phone. The same holds after an **Allow** that couldn't be stored. `GET` then answers as if nothing waited, and Settings → Phones says that the request has ended. In place of **Compare numbers…** it has **Dismiss**, which frees the place as a refusal does. It does nothing to a request that can still be allowed. Someone who renewed their own phone's key doesn't have to wait this way.

**Someone else has the device key.** They can offer a key before the phone does. The digits on the laptop are then not on the phone, and the user refuses. They can also be first again after every no and every five minutes, and so keep the real phone from setting up approving. That gives them no right to approve, but they can already do everything else the phone may do. So Settings → Phones and the text for `key-waiting` tell the user what to do: if you didn't start this, remove the phone and pair it again.

A phone that may already approve can offer a new key. The old one counts until the user allows the new one. **Stop approving** in Settings → Phones deletes the key and needs no question. The laptop can't check that a key is in a Secure Enclave or needs Face ID. That depends on the phone's app, as for the device key.

### Approving from the phone

All of these must hold, and the laptop checks each one:

- the phone has `approve` and an approval key, from the setup above;
- the tool is `write_note`, on an explicit list, so a tool added later is refused until someone adds it;
- a model proposed the note. Approving a "Save as note" stays on the laptop, where it was asked for. The phone may refuse one, because nothing is written then;
- the note is a **new file**: `expectedVersion` is empty;
- the folder grant is live, the approval is pending, and the task isn't `needsReview`;
- the request repeats the `binding` of the approval the phone displayed;
- the **approval key** has signed what the phone showed. iOS asks for Face ID or the passcode for that one signature, after a dialog that names the file, the folder and the laptop (see "What the phone asks");
- it signed at most 60 seconds ago by the gateway's time, which is part of what it signs.

`Host::approve_remote` checks all of them under the locks that the decision is stored under, so nothing they depend on can change in between. `laptop_only` in the view and the check are the same function. So what the phone offers and what the laptop accepts can't drift apart. There is no fallback to the device key in any build.

**What the approval key signs.** One text, under `flare-desk-approve-v1`: the host ID, the device ID, the operation ID, the gateway's time, the approval ID, the binding, the kind of action, and hashes of the folder's label, the file's name and the whole note, then whether it replaces a file, was written without reading, or wasn't asked for, and a hash of the files the model had read. The phone builds it from what is on its screen, never from a new answer. The laptop builds it from what it stored. The binding alone would not be enough: it doesn't cover the folder or the warnings, and a forged view could show one note and carry the real binding of another. The phone doesn't have to notice that. The signature then fits nothing on the laptop, and the answer is `invalid`.

**What the phone asks.** The phone's host keeps a copy of the note when the user opens it, and the page shows that copy. A later change on the laptop ends the review, and never changes what is on the screen or what is signed. The buttons come after the end of the note. Then there are two questions:

1. A dialog of iOS with text from the phone's host: "Create “team-lead.md” in “Project” on “Studio”". It is needed because Face ID shows no text. iOS shows the app's text only with Touch ID and the passcode.
2. Face ID, Touch ID or the passcode, for that one signature.

The time in the signature is taken after the dialog, just before Face ID. Once the user has confirmed, the phone checks that the note it showed still waits, and sends the decision. Either question may stay open for a minute, because iOS can drop one without a word when something else is on the screen. After that it counts as **Cancel**, and a late answer is ignored. The app takes its own dialog off the screen then. Only one question is open at a time. If the task changes while the note is shown, the review ends: the phone says so, and the new note has to be read and approved on its own.

The digits for a new approval key are on the phone's screen only while the laptop's newest signed word is that this very key waits. They go eight seconds after that word, or when the app leaves the foreground, so the phone keeps asking while it shows them. It doesn't change its device key meanwhile, because that would end the request.

**After a lost answer.** The phone sends exactly the same request again, signature included, every few seconds until 75 seconds after the first. The laptop answers a repeat with what it did the first time, so nothing is decided twice and nobody is asked again. A refusal of a repeat proves nothing, so the phone then asks for the task: a note that no longer waits was decided, and the task shows how. Only a note that still waits after 75 seconds was never decided by that request. The phone says so, and the user can decide anew from the note itself. The signature is only in the app's memory. If iOS ends the app meanwhile, the phone knows the operation, the task and the approval's ID from its storage, and asks for the task in the same way.

An answer counts only if it has this approval in it, and no longer as pending. The answers to decisions aren't signed, so whoever controls the laptop's address could still misreport the result: say that a note was written when it wasn't, or the other way round. They can't approve anything with that. The laptop's own window shows what happened. A signed answer, bound to the request's nonce, is an open item of the release gate.

**The phone's approval keys.** The name of a new key is saved before the laptop hears of it, once the user has confirmed its first use. The phone deletes a key only when it has the laptop's signed word that the key neither counts nor waits, when the laptop is forgotten or paired again, or at the start if no record names it. A key whose offer got no answer is kept for 75 seconds more by the gateway's clock, also after a restart, even if the laptop says that none waits. The offer could still arrive, and without the key the phone would report somebody else's. Trying again meanwhile offers the same key. No key is offered while a change of the device key isn't finished, because finishing it would end the offer.

**Characters that can't be seen.** One list, `unseen` in `devices.rs`, says which characters show nothing or reorder the text around them. The laptop refuses them in names, and the phone warns when a name or the note has one. In the note, line breaks, tabs and direction marks are fine. Joiners and variation selectors are fine everywhere, since emoji and some languages need them.

The approval key exists only while the phone has a passcode: iOS deletes it when the passcode is turned off, and the phone then says that approving has to be set up again. A new face or a changed passcode doesn't delete it, because changing either needs the passcode. The Simulator can't hold such a key. It asks the same question for a key in a file, so the questions can be tried there, but the Enclave's own rule can't.

**Bodies and answers.** Approving sends `{operationId, binding, time, signature}` and denying `{operationId, binding}`. Denying needs no approval key, because nothing is written, and is possible for a note that would replace a file too. Both answer with the task as it now is. `approval-changed` means that the binding isn't the stored one, `busy` that nothing was decided and the user can try again, `signature-expired` that Face ID is needed again, and `forbidden` that one of the rules doesn't hold. An exact repeat of an approval that was stored gets its answer. The laptop keeps the hash of the request it accepted and compares only that, before every other rule. So it doesn't matter that the signature is old, that the folder has another label by now, or that the phone may no longer approve: the note was written, and the phone must not hear that it was refused. The phone must still be paired and have `view`. The same operation with anything else in it, a new signature included, gets `already-decided`. Like the phone that decided, the hash is left out of exports. The request's time is checked again under the lock. So an approval that is still pending after 75 seconds was never decided by that request.

**Folder labels.** Two shared folders can have the same name. The phone then gets "Project (in Work)" and "Project (in Home)", and a number is added if that isn't enough. It never gets a whole path, and a folder directly in the home folder is "Project (in the home folder)", because that folder's name is the account's. If the home folder itself is shared, it is "Home folder". This label is shown, signed and checked. It counts every folder that was ever shared, so it stays the same when another one is no longer shared. If a second folder of that name is shared while the phone shows a note, the signature no longer fits and the phone has to show the note again.

The write then takes the existing path, with its check of the file's version just before writing. A note marked `withoutReading` or `unrequested` carries the same warning on the phone, and `readFiles` names the files the model had read.

### Always on the laptop

- Replacing an existing file. The phone can't show what would be lost.
- Settling an action whose outcome is unknown (`needsReview`).
- Sharing or removing a folder; settings, models and the system prompt.
- Deleting, exporting or importing history.
- Pairing, removing or widening a phone, and resetting the host key.
- "Save as note" and retry, in this version. Both work on the laptop as today.
- Any new write tool, including the Android phone-control tools, until its own review.

## Changes to the code

### Store: `src-tauri/src/store.rs`

The schema moves to 3. The change only adds tables, and an older app refuses the newer file, as now. The records and their rules are in `devices.rs`.

```sql
CREATE TABLE devices(id TEXT PRIMARY KEY, data TEXT NOT NULL); -- laptop: paired phones
CREATE TABLE laptops(id TEXT PRIMARY KEY, data TEXT NOT NULL); -- phone: paired laptops
```

- A `devices` row has the name, public keys, capabilities, allowed folders, Tailscale login, and the paired, last-seen and revoked times. Last-seen is written at most once a minute.
- A `laptops` row has the name, address, host ID and public key, this phone's device ID, the names of its key and of one that may be replacing it, and any unanswered operation.
- `meta` gains `gateway`: on or off, the port, the address, the time reserved for the gateway's clock, and the public half and name of the laptop's key. Once that is stored, a missing private key is an error to show and not a first run.
- `Store` gains the change counter. It moves after every commit except a last-seen time.

### Contract: `contract.rs` and `src/host/contract.ts`

There are two optional fields, so the contract version stays 1: `Task.remote { device, requestHash }` and `Approval.decidedBy { device, operation, request }`. The snapshot for the laptop's page has the names of the phones that wrote or decided something, also of removed ones. `ownerDevice` stays the laptop.

### Files

| File                                                | Change                                                                                                                                                                                                      |
| --------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `src-tauri/src/remote.rs` (new)                     | Wire types, the projection from host types, signed text, verification, error codes. Built on every platform                                                                                                 |
| `src-tauri/src/keys.rs` (new)                       | The `KeyStore` trait and its implementations                                                                                                                                                                |
| `src-tauri/src/devices.rs` (new)                    | Records of paired phones and laptops, and the rules for changing them                                                                                                                                       |
| `src-tauri/src/gateway.rs` (new)                    | Listener, checks, limits, pairing, endpoints, streams. Desktop and tests                                                                                                                                    |
| `src-tauri/src/phone_folders.rs` (new)              | Which shared folders a phone may ask about, and which never                                                                                                                                                 |
| `src-tauri/src/phones.rs` (new)                     | The `phones_*` commands, the dialog that asks about a phone, and the drawing of the code. Desktop                                                                                                           |
| `src-tauri/src/companion.rs` (new)                  | The phone's client: address rules, hello, signing, reconnecting, unanswered operations. Mobile and tests                                                                                                    |
| `src-tauri/src/laptop.rs` (new)                     | The `companion_*` commands, the one open laptop, and how far a pairing is. Mobile and tests                                                                                                                 |
| `src-tauri/src/host.rs`                             | `submit_remote` and `approve_remote`, and a shared inner submit. No change to the worker loop                                                                                                               |
| `src-tauri/src/lib.rs`                              | `companion_*` commands on mobile, and start-up of the gateway and the companion. The page says when it is hidden or shown again, since iOS reports a glance at Control Center as leaving but not the return |
| `src-tauri/src/export.rs`, `diagnostics.rs`         | Drop `remote`, `decidedBy` and keys that name a phone from exports, and from files being imported. Add the two diagnostic facts                                                                             |
| `src-tauri/Cargo.toml`                              | `axum` (`default-features = false`, with `http1`, `json`, `tokio`) and `hyper` for desktop, `ring`, `qrcode`, `security-framework` for Apple, `keyring-core` with stores for Windows and Linux              |
| `src-tauri/gen/apple/project.yml`, `Info.plist`     | `NSCameraUsageDescription` and `NSFaceIDUsageDescription`                                                                                                                                                   |
| `src-tauri/capabilities/debug/companion.json` (new) | `barcode-scanner:allow-scan`, `allow-cancel` and `allow-request-permissions`, for iOS debug builds only                                                                                                     |
| `src/host/companion.ts` (new)                       | Typed calls and a subscription to `companion-changed` events                                                                                                                                                |
| `src/PairedPhones.tsx`, `src/Companion.tsx` (new)   | The laptop's settings section, and the phone's laptop screens                                                                                                                                               |
| `src/App.tsx`                                       | The "On this phone / On my laptop" switch                                                                                                                                                                   |

`companion.ts` does not implement `DeskHost`. Most of that interface has no remote meaning, and a shared one would invite sending a laptop task to the phone's own host.

**No change to the content security policy.** #9 asked for a trusted host in the API client and the policy. The connection is made in Rust, so the page needs no network permission, and page content has no way to change the address. `endpoint()` in `runtime.rs` keeps its loopback-only rule. The companion's client is separate: HTTPS only, no redirects, no proxy, and normal certificate checks with no way to skip them. The one exception is a debug build for the Simulator, which can reach the gateway on the same Mac without Tailscale: see [Two apps on one Mac](#two-apps-on-one-mac). The laptop has no exception.

**iOS networking.** Apple's definition of a local network leaves out VPN interfaces ([TN3179](https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy)), so reaching a tailnet address should not raise the local network prompt. App Transport Security is described for Apple's URL Loading System, which a Rust client doesn't use, and the connection is HTTPS in any case. Both are readings of the documentation, to be checked on a real phone; the Simulator doesn't implement local network privacy. Tailscale for iOS needs iOS 16, one version above Desk's minimum.

## What the interface shows

The phone always names where work runs: **On this phone** or **On Studio**. Laptop views are held in memory only, so an unreachable laptop after a restart shows an empty list and an explanation, not old content. Caching is part of #11.

| State                       | Phone                                                                                                                                                  | Laptop                                                        |
| --------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------- |
| Connecting                  | "Connecting to Studio…"                                                                                                                                |                                                               |
| Unreachable                 | "Can't reach Studio. Check that it is awake, Flare Desk is open, and Tailscale is on for both." Loaded text stays, marked with its time. **Try again** | The phone's last-seen time                                    |
| Lost during a task          | "Connection lost. Losing it doesn't stop the task on Studio." Stop is disabled, since it couldn't be delivered                                         | The task continues                                            |
| Send not confirmed          | "Checking whether Studio got this…", then the task, or "Not sent. Send again?"                                                                         |                                                               |
| Laptop busy                 | "Studio is working on another task", with a link to it                                                                                                 |                                                               |
| Conversation changed        | The new messages, with the draft kept                                                                                                                  |                                                               |
| Waiting for approval        | The full note and **Approve** or **Deny**, or "Approve this on Studio" with the reason                                                                 | The usual card. After a decision: "Approved on Alex's iPhone" |
| Outcome unknown             | "Check this on Studio", with no buttons                                                                                                                | The usual notice                                              |
| Revoked                     | "This phone was removed from Studio." Views and keys are deleted. **Pair again**                                                                       | Listed under "Removed"                                        |
| Different Tailscale account | "This phone is signed in to Tailscale with another account"                                                                                            |                                                               |
| Different laptop key        | "This is not the laptop you paired with." Nothing is sent. **Pair again**                                                                              |                                                               |
| Version mismatch            | "Update Flare Desk on this phone" or "on Studio"                                                                                                       | "An older phone app tried to connect"                         |
| Gateway can't start         |                                                                                                                                                        | The reason: port in use, or keychain unavailable              |

"Unreachable" doesn't guess the cause. From the phone, a sleeping laptop, a closed app and Tailscale being off can look the same.

## Testing

### Without two devices

- **Rust, one process:** a real `Host` with the fake runtime, the gateway on a random loopback port, and the companion client with in-memory keys. This covers pairing, listing, watching, cancelling, submitting and approving.
- **A stand-in for Serve:** a small test proxy that removes and adds the Tailscale headers as documented. It can also drop a reply after the laptop has committed, cut a stream, delay, and repeat a request byte for byte.
- **Attack cases:** a changed method, path, body, time, nonce or host ID; a replay before and after a restart; an unknown, revoked and under-privileged device; a missing or different login; a wrong `Host`; any `Origin`; oversized and slow requests; a second use of a pairing code; an approval with a stale binding, an existing target or the wrong key.
- **Leak checks:** fill a store with marker strings in every private field, then assert that none appears in any response, log line, export or diagnostic report.
- **Interface:** Playwright with simulated IPC, as the current tests do, for each row in the table above.
- **Two apps on one Mac:** the desktop app and the iOS Simulator over loopback, with a pasted code. This exercises the interface and lifecycle, not Tailscale.

#### Two apps on one Mac

A debug Simulator build started with `FLARE_DESK_LOOPBACK=<port>` stands in for Tailscale Serve itself. It sends its requests to `http://127.0.0.1:<port>` with the `Host` and `Tailscale-User-Login` headers that Serve would add. Everything else stays: the address in the code, the pinned key, the signed greeting and every signature. The gateway needs no exception, since [any program on the laptop can already do this](#checks-on-each-request), and gains nothing by it without a key. Release builds and builds for a phone don't contain it.

1. Start the desktop app with `FLARE_DESK_PHONE_ACCESS=1`, open **Settings → Phones** and set it up without running the command. Any address of the right form will do, such as `https://studio.example.ts.net:7443`. Note the port in the command.
2. Build the app with `npm run tauri ios build -- --debug --target aarch64-sim` and install it. Then start it with `SIMCTL_CHILD_FLARE_DESK_LOOPBACK=<port> xcrun simctl launch booted com.flarellm.desk`.
3. Choose **On my laptop** and paste the code.

Without anyone to answer the desktop's dialog, a stand-in laptop with a pretend model can take its place: `FLARE_DESK_STAND_IN=<empty folder> cargo test --lib a_laptop_for_the_simulator -- --ignored`. It writes the port, the code and the digits to that folder. It shares two made-up folders and allows both for the phone; a file named `no-folders` takes them away. It also lets the phone approve notes, twelve seconds after the phone asked, and writes them to a folder inside.

### Still needs real devices

- Secure Enclave keys, Face ID and the locked-phone rule.
- Scanning with the camera.
- Serve itself: certificates, streaming, name lookup inside the iOS app, moving between Wi-Fi and cellular.
- No local network prompt, on iOS and on macOS.
- Laptop sleep and wake, phone suspension for several minutes, and revoking while the phone is offline.
- A second tailnet device without a key, and the tailnet policy.

[Testing the phone companion on a real iPhone](real-device-test.md) goes through these in one sitting and says which have to wait.

## Alternatives considered

| Decision            | Recommended                                    | Alternatives, and why not                                                                                                                                                                                                                                                                                                                                                  |
| ------------------- | ---------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Reaching the laptop | Tailscale Serve in front of loopback           | **Binding to the Tailscale address:** Desk would manage certificates, and an address mistake would expose it. **Embedding Tailscale:** a second node and a Go runtime in the app. **Local network with Bonjour:** works only at home and widens who can connect. **A relay of our own:** against the roadmap.                                                              |
| Authentication      | A signature on every request                   | **A bearer token:** simpler, but whoever answers at the laptop's name collects it, and it can be copied from a phone. **Tailscale identity alone:** the roadmap rules it out, and a local program can forge the header. **Client certificates:** Serve ends TLS before Desk sees them. **A signed login, then a session token:** saves little and adds a stealable secret. |
| Encryption          | HTTPS from Serve                               | **Noise inside HTTPS** (the `snow` crate) would hide content from a hostile tailnet administrator. For a personal tailnet that is the user. Every request and stream would need its own framing, so revisit it if shared tailnets become a target.                                                                                                                         |
| Signature format    | One small fixed text                           | **HTTP Message Signatures (RFC 9421):** standard, but its choice of components is flexibility we would have to restrict again.                                                                                                                                                                                                                                             |
| Phone key           | Secure Enclave                                 | **Tauri's Stronghold plugin:** unlocked by a password that the app would have to store. **A keychain secret:** can be read by code in the app. Kept for the Simulator.                                                                                                                                                                                                     |
| Pairing             | QR code, plus a confirmation and six digits    | **Typing a short code:** needs a password-authenticated key exchange to be safe. **QR code alone:** a photographed code would pair silently.                                                                                                                                                                                                                               |
| Live updates        | Server-sent events that begin with a full view | **WebSocket:** two-way, which isn't needed, and it would need its own signing rules. **Event replay:** stored events have no text. **Polling:** repeats up to 64 KiB of text each time. Long polling is the fallback.                                                                                                                                                      |
| Data shape          | Separate remote types                          | **Reusing `Snapshot`:** leaks paths and settings, today and with each new field.                                                                                                                                                                                                                                                                                           |
| Server library      | `axum`, on `hyper` connections                 | **`axum` alone:** its own server has no limits on connections, headers or time. **`hyper` alone:** bodies and event streams would be hand-written on a security boundary. Routing is one function either way, so that no endpoint can skip the checks.                                                                                                                     |
| Running Serve       | Show the command                               | **Desk runs it:** easier, but it changes network exposure on the user's behalf, and the command's location and permissions vary by install. Revisit after real use.                                                                                                                                                                                                        |

### Product choices made here

| Choice                                   | Decision                                                                                                    | Why, and the alternative                                                                                                                                                                            |
| ---------------------------------------- | ----------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| May a phone approve notes?               | Yes: new files only, Face ID or passcode each time, off until allowed in a dialog of its own                | A new file destroys nothing, and the approval shows all of it. Keeping approvals on the laptop is safer still, but leaves a task stuck until the user is back. Dropping task 10 gives that version. |
| How much history does a phone see?       | All laptop conversations, without the contents of files the model read                                      | Watching work started on the laptop is the point of the companion. Showing only the phone's own conversations would protect more if it is lost unlocked. Revocation limits that loss.               |
| May a phone ask about files?             | Yes, reading only: each folder allowed for each phone, off by default, never the home folder or `~/Library` | One switch for all folders is simpler, but would open a folder that is shared later for a question on the laptop.                                                                                   |
| Who can read those answers?              | Every paired phone, and the dialog says so                                                                  | Hiding conversations from some phones would protect more, but is a much larger change.                                                                                                              |
| Does the app run with its window closed? | Not in this version. The phone says the app must be open                                                    | A menu bar mode changes how the app behaves for everyone and keeps a listener alive unseen. It should be a separate task.                                                                           |

## What sync and routing can build on

[#11](https://github.com/sauravpanda/flare-desk/issues/11) needs these parts, and this version fixes them so that it doesn't have to change them:

| #11 needs                              | Provided here                                                                                                                        | Added by #11                                                                                                       |
| -------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------ |
| Stable device identity                 | `ownerDevice`, the host ID, and a device ID that survives key rotation and address changes                                           | Nothing                                                                                                            |
| Operations that can be delivered twice | `operationId`, a request hash, and `GET /v1/operations/{id}`                                                                         | A queue on the phone that the user can see and cancel. A queued request is sent only after checking its operation  |
| Per-device cursors                     | Per-task `sequence`, and one place in `Store` that runs after every commit                                                           | A change log ordered across tasks, written in that same commit, and `GET /v1/changes?after=`                       |
| Deletions                              | Tombstones already exist for conversations. Submitting to a deleted one answers `410 deleted`, so a late request can't bring it back | Sending tombstones, how long they are kept, and tombstones for operations, whose record goes with the conversation |
| Conflicts                              | `after` on submit, with `409 conversation-changed`                                                                                   | Rules for edits made offline                                                                                       |
| Routing                                | The owner is explicit on every task, and the phone names where work runs                                                             | Laptop capabilities and context size in an endpoint, and the Automatic rule                                        |
| Files                                  | Nothing. File contents stay on the laptop                                                                                            | Resumable transfer, behind its own capability                                                                      |
| Growth without breaking old apps       | Protocol range, unknown fields ignored, capabilities off by default                                                                  | A new `sync` capability, widened on the laptop. Existing pairings don't gain it by updating                        |

Two rules carry over: only the owner changes a task, and a task with side effects is never moved to another device.

## Tasks

Each is one PR. Tasks 1 to 7 are the thin slice: pair, list tasks, watch one, cancel it. Until task 9 lands, phone access sits behind a developer switch and is off in release builds: the gateway is compiled only into debug and test builds, and a debug build listens only when it is started with `FLARE_DESK_PHONE_ACCESS=1` and phone access is on. The controls that turn it on (Settings → Phones) are under the same switch. On the phone, the client, its commands, the camera and the screens are in debug builds only. The camera's usage text is in every build's `Info.plist`, which has no debug variant.

| #   | Task                       | Depends on | In parallel with |
| --- | -------------------------- | ---------- | ---------------- |
| 1   | Check Serve with a probe   | none       | everything       |
| 2   | Remote types and signing   | none       | 1, 3             |
| 3   | Device records and keys    | none       | 1, 2             |
| 4   | Gateway                    | 2, 3       | 5                |
| 5   | Phone client               | 2, 3       | 4                |
| 6   | Laptop interface           | 4          | 7                |
| 7   | Phone interface            | 5          | 6                |
| 8   | Submit from the phone      | 6, 7       | 9                |
| 9   | Hardware keys and rotation | 6, 7       | 8                |
| 10  | Approve from the phone     | 8, 9       | 11               |
| 11  | Folder use from the phone  | 8          | 10               |
| 12  | Release gate               | all        | none             |

**1. Check Serve with a probe.** Files: `scripts/serve-probe.mjs`, `docs/phone-companion-setup.md`. A loopback server that prints headers and sends an event each second.

- [ ] Run on a real tailnet, with versions and date recorded.
- [ ] Events arrive one by one for ten minutes on a phone, or the fallback is chosen.
- [ ] Identity headers behave as documented, including a forged one.
- [x] The guide covers turning Serve on and off, and the public log of machine names.

**2. Remote types and signing.** Files: `remote.rs`, `remote_tests.rs`, `lib.rs` (module line), `Cargo.toml`.

- [ ] Fixed test vectors for the signed text; every single-field change is rejected.
- [ ] The marker test shows that no private field survives the projection.
- [ ] Unknown fields are ignored, and an unknown state or approval kind has no actions.

**3. Device records and keys.** Files: `store.rs`, `keys.rs`, `keys_tests.rs`, `lib.rs` (module line), `Cargo.toml`.

- [ ] Schema 1 and 2 databases open with their data intact, and an older app refuses the new schema.
- [ ] Device records save, load and revoke; the change counter moves after commits only.
- [ ] The laptop key survives a restart in the macOS keychain. A missing or refused key is an error, not a new identity.
- [ ] No secret appears in the database file.

**4. Gateway.** Files: `gateway.rs`, `gateway_tests.rs`, `lib.rs`, `Cargo.toml`. Hello, pairing, list, get, stream, cancel, revoke.

- [x] Nothing listens until phone access is on, and then only on `127.0.0.1`.
- [x] Every attack case for these endpoints is refused with no state change.
- [x] Revoking closes an open stream within a second. Dropping a stream doesn't cancel the task.
- [x] A stream reopened mid-reply ends with exactly the stored text.

**5. Phone client.** Files: `companion.rs`, `companion_tests.rs`, `lib.rs`. Developed against fixed responses from task 2, then run against the gateway by whichever of 4 and 5 lands second.

- [x] Refuses plain HTTP, redirects, bad certificates, addresses outside `.ts.net`, and a wrong host key.
- [x] Reconnects after a cut and after suspension, and reports each state in the table above.
- [x] Learning of a revocation deletes the keys and views.

**6. Laptop interface.** Files: `phones.rs`, `src/PairedPhones.tsx`, `src/host/companion.ts` (laptop calls), `src/App.tsx`, `lib.rs`, `tests/phones.spec.ts`.

- [x] Setup, QR code with countdown, native confirmation, list, rename and remove.
- [x] Removing the last phone stops the gateway and shows the command that turns Serve off.

**7. Phone interface.** Files: `laptop.rs`, `laptop_tests.rs`, `src/Companion.tsx`, `src/host/companion.ts` (phone calls), `src/App.tsx`, the capability and plist files, `tests/companion.spec.ts`. Tasks 6 and 7 share two files; whichever lands second rebases.

- [x] The app keeps one `Companion` for each laptop, and opens a new one after pairing again.
- [x] After pairing again, or after forgetting a laptop, the screen says when the laptop may still list the old entry.
- [ ] Scan or paste, list, watch and stop, usable with VoiceOver and the keyboard. Paste, list, watch and stop work in the Simulator, and with the keyboard in browser tests. Scanning needs a real phone, and VoiceOver has not been tried.
- [x] The device that runs the work is always named.
- [ ] The slice works between the Simulator and the desktop app on one Mac. Done with the real host and gateway, but with the stand-in laptop above in place of the desktop window and its dialog.

**8. Submit from the phone.** Files: `host.rs`, `host_tests.rs`, `gateway.rs`, `companion.rs`, `contract.rs`, `export.rs`, `src/Companion.tsx`.

- [x] A reply lost after the commit, then a retry, gives one task.
- [x] A reused operation ID with other text, a changed conversation, a deleted conversation and a busy laptop are each refused.
- [x] The phone can't affect settings or earlier messages.
- [x] A phone's task gets no tool results, calls, page text or custom system prompt, on either runtime. The next task from the laptop gets all of them.
- [x] Retrying a phone's message on the laptop, or retrying that retry, keeps these limits and gets no folder, also after an export and import.
- [x] The phone shows `withheld` under an answer.
- [x] An app killed while sending never resends by itself.
- [x] A refusal after a lost answer never counts as "not sent". Only the laptop's answer to `GET /v1/operations/{id}` settles that.
- [x] A changed conversation comes back whole, and the phone shows it before the user sends again.
- [x] The phone says when a message can't use files and pages that were read earlier.

**9. Hardware keys and rotation.** Files: `keys.rs`, `gateway.rs`, `companion.rs`, `src/PairedPhones.tsx`, `src/Companion.tsx`.

- [ ] Checked on a real iPhone:
  - A key is made, is still there after the app was closed, and signs a request that the laptop accepts.
  - While the phone is locked, its use is refused, not reported as missing. `lock_test.rs`, which only debug builds for iOS have, tries that and shows the result.
  - `list` names the key, and deleting it works.
  - After a restore to another phone it is gone. What happens to it when the app is deleted is written down here.
- [x] A lost reply during rotation leaves the phone working.
- [x] A request checked with the old key does nothing once the key is replaced: the key that verified it is passed to `still`, which compares it under the store lock.
- [x] The laptop signs its `revoked` answer over the request's nonce, and the phone deletes nothing without that signature.
- [x] A key left by an app that was killed in the middle of pairing is found and deleted. `delete_unused_keys` in `devices.rs` does it when the phone's app starts, before it can pair.
- [x] "Reset phone access" gives the laptop a new key and removes every phone, also when the old key is missing.
- [x] Release builds for devices can't use the software key: naming it there doesn't compile.

**10. Approve from the phone.** Files: `host.rs`, `keys.rs`, `gateway.rs`, `companion.rs`, `contract.rs`, `export.rs`, `src/Companion.tsx`, `project.yml`, `Info.plist`.

The laptop's part:

- [x] The laptop asks whether a phone may approve notes in a native dialog of its own, with six digits that the phone shows too, and the default is no.
- [x] Approve and deny both record the deciding device, and repeating either is safe.
- [x] What the user approves is bound to the text, the file, the folder and the warnings the phone shows. Otherwise a forged view could show one note and carry the real binding of another approval.
- [x] Every rule under "Approving from the phone" has a test that breaks only that rule.
- [x] Deciding on both devices at once gives one decision and at most one write.
- [x] Only the key whose digits the user compared is stored, together with the right to approve. A key that comes first, or while the dialog is open, gains nothing.
- [x] An approval's signature is refused after 60 seconds, but an exact repeat of a stored decision still gets its answer.
- [x] Shared folders with the same name have different labels on the phone and in what it signs.
- [x] Changing the device key, however often, brings no new challenge while a key waits.
- [ ] Names that only look alike are told apart or refused, for folder labels and note paths together: Unicode forms, joiners, extra spaces, U+3164 and similar.
- [x] One dialog is open at a time, with a pause after each.
- [x] The laptop says which phone decided, under the note's result and when it asks whether a note was saved: "Approved on Alex's iPhone" or "Denied on Alex's iPhone". It uses the name the phone has now, or had when it was removed.
- [x] A request that has ended is shown as such, and the user can dismiss it.

The phone's part:

- [x] Setting up approving: the phone shows the digits only for its own key, and says what to do when another key waits.
- [ ] The approval key is in the Secure Enclave and needs Face ID or the passcode for each use. No build for a phone has another way to approve. Built, but the Enclave's part has only been compiled: the Simulator can't hold such a key.
- [x] The phone signs what is on its screen, and asks for nothing again before signing.
- [x] After a lost answer, a refusal doesn't count as "not decided". The task's own state does.
- [ ] Checked on a real iPhone: Face ID each time, with the file, folder and laptop named.

**11. Folder use from the phone.** Files: `phone_folders.rs`, `gateway.rs`, `host.rs`, `remote.rs`, `phones.rs`, `src/PairedPhones.tsx`; then `companion.rs`, `src/Companion.tsx`.

The laptop's part:

- [x] Off by default, for each folder and phone, and allowed only by the laptop's dialog. The phone gets names, never paths.
- [x] Reading only. A call to write is refused, and a hidden file stays closed.
- [x] Earlier contents stay out, also from the same folder.
- [x] A folder, sharing or phone that is taken away ends the task: before a call, between two calls and during the last answer.
- [ ] A security review of its own.

The phone's part:

- [x] The phone offers the folders it may ask about, for one message at a time, and never sends the message without the folder on its own account.
- [x] What the laptop takes back when a folder is taken away leaves the phone's screen too: the text and the names of the files.
- [ ] Checked on a real iPhone.

**12. Release gate.** Files: `docs/phone-companion-setup.md`, `docs/quality-gates.md`, `docs/task-foundations.md`, `README.md`, `diagnostics.rs`, `lib.rs` (removes the developer switch).

- [ ] The real-device checklist is complete and dated.
- [ ] Slow uploads through the real Tailscale Serve are checked: whether Serve passes a message on as it arrives or holds it until it is complete, and that the 10-second limit and cutting off stalled requests still work.
- [ ] The dialogs for pairing and approving are checked by hand: a real press of Return on macOS refuses, a double click on "Allow" doesn't answer a dialog that waits behind it, and on Windows and Linux only "Allow" allows. Esc, the close button and Return refuse there.
- [ ] The laptop signs its answer to a decision, bound to the request's nonce, and the phone believes no other.
- [ ] A separate security review of tasks 2 to 11 has no open serious finding.
- [ ] Decided: whether a folder's permission should belong to the folder itself. Now it belongs to the path, so another folder that is put at the same path has it too.
- [ ] Decided: what happens when a shared folder is on a network volume that hangs. The host looks at folders under the store's lock, so the whole app could hang with it.
- [ ] Decided by the user: whether asking about a folder needs no Face ID, as now. The alternative is Face ID when a folder is chosen, good for a limited time.
- [ ] Local-only use and the extension behave as before.

Tasks 3, 8 and 10 touch files that other sessions are changing (`store.rs`, `host.rs`), so each should start from the latest `main`.
