# Reading Gmail

Status: built, in macOS debug builds only, and never tried with a real account. [Connecting your Gmail](gmail-setup.md) is the guide for users. It covers read-only Gmail in the desktop app: connecting one account, asking about its mail, and disconnecting. Calendar and other apps come later.

## Decided, and can still be changed

1. **The app uses Google's MCP server for Gmail**, not the ordinary API. Google's rules from 1 February 2027 ask for that. [Why, and what we lose](gmail-mcp.md). The old way in is gone from the code.
2. **The guide recommends a Personal project**, with Testing as the fallback. A project can't change its kind later, but the user can make another one.
3. **Phones never see a conversation that used mail**, not even its other messages.

Every other choice is made below and can be changed in review.

## Summary

- The user makes their own Google Cloud project and OAuth client, and hands it to the app in Settings, as the file that Google offers for download. A build can also carry a client, and the user's own is used first. Nothing of either is in the repository.
- Signing in happens on Google's page in the user's normal browser. The app asks for `gmail.readonly`, and for `openid email` to learn the account's address. Nothing else.
- The Mac talks straight to Google. There is no server of ours.
- The user turns Gmail on for a question. The app turns the question into a search, picks a few messages and cleans them. The model only reads the text and has no tools.
- No email body is ever written to disk. A conversation keeps the answer and, for each email used, its sender, subject, date and IDs.
- Disconnecting revokes the access at Google and deletes the key, those records and the answers that came from mail.
- Paired phones never see a conversation that used mail.
- On 20 made-up questions the app found the right mail every time. Read closely, the Better model answered 15 well and the Fast one 14. **Fast repeated an order that was planted in a mail.** See [Results](#results).

## What Google's documentation says

Read on 25 December 2026.

**Signing in** ([installed apps](https://developers.google.com/identity/protocols/oauth2/native-app)). Desktop apps open the system browser and receive the answer on `http://127.0.0.1:<random port>`. Google refuses embedded web views and no longer supports custom URL schemes or copying a code by hand. PKCE with `S256` and a `state` value are recommended; this app requires both. The client secret of a desktop app is not treated as confidential. The user can refuse a permission and still finish, so the granted `scope` has to be checked.

**Which project** ([audience](https://support.google.com/cloud/answer/15549945)).

| Kind                     | Who can sign in                      | How long a sign-in lasts                         | Google's review                                       |
| ------------------------ | ------------------------------------ | ------------------------------------------------ | ----------------------------------------------------- |
| **Personal**             | Only the account that made it        | No seven-day limit                               | None, and no warning screen                           |
| **External, Testing**    | Up to 100 listed test users          | **Seven days**, then the user must sign in again | None, but a warning screen                            |
| **External, Production** | Anyone, or 100 people until reviewed | No seven-day limit                               | Needed for a public app that asks for this permission |

Personal has to be chosen when the app is first set up, and can't be changed later. Google's page doesn't say outright that it allows Gmail's permissions, so the first real sign-in has to show that. Testing is the fallback.

A sign-in can also end early ([refresh tokens](https://developers.google.com/identity/protocols/oauth2)): the user revokes it, changes their password, or doesn't use it for six months. A client unused for six months is deleted ([clients](https://support.google.com/cloud/answer/15549257)). The same page says that the client secret can be seen only once, when it is made.

**A public release.** `gmail.readonly` is a [restricted scope](https://developers.google.com/workspace/gmail/api/auth/scopes). A public app needs Google's [review](https://developers.google.com/identity/protocols/oauth2/production-readiness/restricted-scope-verification): a verified brand and domain, a privacy policy, a video, and a reason why less access wouldn't do. A yearly security assessment may be needed too: Google's pages don't agree on when. [A Google client for everyone](gmail-shared-client.md) has the details, and how a build gets such a client. Use of the data must also follow the [limited use rules](https://developers.google.com/terms/api-services-user-data-policy).

## Google's rules for AI tools

Read on 25 and 27 December 2026: the [AI tools addendum](https://workspace.google.com/terms/ai-tools) (last changed on 21 December), [usage tiers](https://developers.google.com/workspace/guides/quota-usage-tiers), [quotas](https://developers.google.com/workspace/gmail/api/guides/quotas) and the [data policy](https://developers.google.com/workspace/workspace-api-user-data-developer-policy). This is a reading by a developer, not legal advice.

**Which way in.** From 1 February 2027, a tool that "is or is driven by" an AI model "must use a Google MCP", and so must one that "systematically retrieves user data for indexing, embedding, or querying by an AI model". Whether that covers this app is open, so it uses Google's server. [Gmail through Google's MCP server](gmail-mcp.md) has the details.

**How much.** The Standard tier is free and needs no billing account. It allows a project 5,000 requests a day, and a user 15,000 units a minute. A search counts as 10 requests and 700 units, a conversation as 1 and 110, a message as 1 and 60. An ordinary question makes at most two searches and reads three messages, and with "thread" in it one conversation: 24 requests and 1,690 units, so about 200 such questions a day. Two things can add to that:

- **Long conversations.** If a question names a sender or a time and those shown don't fit, the app fetches up to ten conversations more for each search. With that a question takes at most 44 requests and 3,890 units: about 110 a day.
- **More pages.** Until ten emails fit, a search goes on, to three pages at most. A list for a month, or of what needs a reply, often needs them. Then the worst case is 84 requests and 6,690 units: about 60 a day.

Lists are a single search. _"What needs a reply?"_ takes at most 30 requests and 2,100 units, about 160 a day. _"What came in today?"_ takes at most 40 requests and 3,200 units, about 120 a day. When Google is busy, each request is tried up to three times, and those count too.

**Keeping data.**

| Rule                                                                                                                                                                | This design                                                                                           |
| ------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------- |
| No permanent copies of user data, and none kept longer than Google's cache header allows (data policy)                                                              | The text of an email is never stored. Its sender, subject, date and IDs are, with the conversation    |
| Nothing kept after disconnecting (addendum, 2d)                                                                                                                     | Records and answers are cleared. Backups, and an answer the user copied elsewhere, are out of reach   |
| "Google Technical Information" is deleted after 30 days (addendum, 2b). It means things like embeddings, indexes and findings, and "does not include any user data" | The app makes no index or embeddings. Whether an answer counts as a "finding" or as user data is open |
| No training or evaluation with user data (addendum, 2f)                                                                                                             | The app does neither. Its measurements use made-up mail                                               |

Answers and records stay until the user deletes the conversation or disconnects. For one person's own mail on their own Mac, that seems reasonable, but the rules make no exception for it.

**To settle before a release:**

- **Encrypting the history.** Google's data policy asks for user data to be encrypted where it is stored. The sign-in key is in the Keychain, but the app doesn't encrypt its history, which holds answers and records. The policy doesn't say whether an encrypted disk is enough.
- Whether the records and answers need an end date, such as 30 days.

## Signing in

1. Settings opens [Google's setup page](https://support.google.com/cloud/answer/15544987), where the user makes a client and downloads it as a file. They choose the file in a system dialog or drop it on the window. The host reads it, so the secret never reaches the page. It takes at most 64 KB, uses only the ID and the secret of a desktop client, and stores them in the Keychain. The page can see that a file was dropped and its path, but it can't name one for the host to read. The host forgets a dropped file after two seconds if the page doesn't ask for it. The file stays where it is, and Settings says that it can be deleted. Pasting the ID and secret is the other way. Then the page has them until it has passed them to the host.
2. The sign-in follows at once. The host listens on `127.0.0.1` with a port that the system picks, makes a random verifier, `state` and `nonce`, and opens Google's page in the default browser.
3. Google sends the browser back to the listener. The host accepts one `GET` for `/` with the right `Host` and `state`. Everything else gets an error page and changes nothing, so a wrong request can't end a sign-in either.
4. The host trades the code and the verifier for tokens, checks that Google granted exactly what was asked for, and stores the refresh token in the Keychain. More or less permission ends the access again. A later answer from Google that names other permissions isn't used either.
5. The account's address comes from the ID token that Google sends with the tokens. The host takes it only if Google issued it, for this client and with this sign-in's `nonce`, if it hasn't expired, and if Google calls the address verified. Its signature isn't checked: Google's guide says that isn't needed for a token that comes straight from Google over HTTPS, and this one never travels another way.
6. The browser shows "You can close this window". It holds no detail of the account.

One sign-in at a time. It ends after five minutes, or when the user cancels. Cancelling also deletes a key that was just stored and ends access that Google just gave. Only then can another sign-in start, because ending the old access late would end the new one too. If Google doesn't confirm it, the app says so. Google's addresses are constants in the code, so nothing the user pastes, and no address in the file, can send a secret elsewhere. Requests to Google use HTTPS only and follow no redirect.

A file beside the history holds a hash of the ID of the client that an account was connected with, and one of its project's number. It is also written after each refresh that Google accepts. If a later build carries another client, the stored key isn't sent with it. Settings says so and offers to sign in again, which keeps the answers. Once the new key is stored, the app ends the old key's access at Google. If Google doesn't confirm that, Settings says so, and a later disconnect tries again and doesn't call the access ended. The old key isn't ended if both clients belong to one project: Google [ends access for a whole project](https://developers.google.com/identity/protocols/oauth2/native-app#tokenrevoke), so the new key would stop working too. If there is no client any more, Settings says that disconnecting removes them.

The page can ask for a sign-in, a cancel and a disconnect, and read the state: the address, whether it works, and an error in plain words. It never sees a token, a code or the secret again.

In the Keychain, the app always deletes an item and makes a new one. It never changes one that is there, because another program could have made it and let others read it.

## What is kept where

| What                                             | Where                           | Until                                      |
| ------------------------------------------------ | ------------------------------- | ------------------------------------------ |
| Client ID and secret                             | Keychain                        | The user removes them                      |
| Refresh token, with the account's address        | Keychain                        | Disconnect                                 |
| Access token                                     | Memory                          | It expires, disconnect, or quitting        |
| Verifier, `state`, `nonce`, code, ID token       | Memory                          | The sign-in ends                           |
| Text of an email                                 | Memory                          | The answer is finished                     |
| Sender, subject, date and IDs of the emails used | The conversation, 10 per answer | The conversation is deleted, or disconnect |
| The model's answer                               | The conversation                | The same                                   |

A follow-up fetches the same emails again by their IDs, also after a restart. Deleting a conversation that used mail compacts the database too.

**Disconnect** revokes the token at Google first. If Google can't be reached, everything here is still deleted. The app always says whether Google ended the access, and if not, that it has to be removed on Google's [connections page](https://myaccount.google.com/connections). Only a success from Google counts as ended, now or in an earlier try. An answer that it doesn't know the token doesn't count, and neither does having no token to send. If the key is missing or the Keychain doesn't give it out, a token in memory is used to revoke, and the key is deleted without reading it.

If the key can't be deleted, the account is shown as not disconnected completely, also after a restart. A small file in the app's data folder remembers that, and nothing about the account. It is written before anything else, and goes with the key. If the key was deleted by hand, the next start or the next sign-in removes the file. A sign-in fails if it can't. The key isn't used any more, and the user can try again.

Then it clears, from every conversation that used mail, the records and every answer from the first use of mail on, because later answers may repeat it. The user's own questions stay. An error that a task ended with is replaced too. A question that is being answered in such a conversation is stopped first, also one without Gmail. Finally the database is compacted, so the old text isn't left in its free space. Backups are outside its reach, and the app says so. Answers from such a conversation can't be saved as notes, because those would be out of reach as well.

The answers are cleared even if the account can't be disconnected. A mark in the database is set before anything else, and goes with the answers. So if the app quits halfway or something fails, the next question about mail clears them first, or else the next start does. If that fails too, the question is refused, so a new answer is never cleared with the old ones. No question about mail begins while the account is being disconnected. Compacting has its own mark: if it fails, for example because the disk is full, the app says that parts of the text may stay in its storage, and tries again at the next start. The same holds for a deleted conversation.

**Errors of a model** aren't stored once a conversation has used mail, because a server can repeat in them what it was sent. The app says something fixed instead.

**An expired sign-in** deletes no conversations: with a project in Testing that would happen every week. Settings offers to sign in again. Signing in with another account means disconnecting first.

**Exports** leave out what a disconnect would clear, because an exported file is out of its reach. **Diagnostics** don't mention Gmail.

## Asking about mail

The user turns on **Gmail** in the message box, next to the shared folder. It stays on for that conversation until they turn it off. A conversation that has used mail never gets a folder, not even later, because earlier answers can repeat what a stranger wrote. The other way round, files that were read earlier in the conversation, for the user or for a phone, are left out of the step that has mail. The answers about them stay.

**The app does the finding.** Plain code, not the model, reads the question:

- _"What did Alex say about the invoice?"_ becomes a search by sender and words.
- _"Summarise this thread"_ takes the thread of the last answer.
- _"What needs a reply?"_ takes recent mail in the inbox where the last message isn't the user's own, and leaves out what Gmail sorts as promotions, social, updates or forums, and mail from addresses such as `no-reply@`. Google's server doesn't give the headers that mark newsletters, so some get through. It looks at the last two weeks.
- _"What came in today?"_ lists the newest mail in the inbox. Words for days, weeks and months set the time.
- _"Why is it cheaper?"_ after an answer is a follow-up, and uses the same emails.

If the question names nothing to look for, the app asks for a sender or a word.

The user sees the search that was used. Words from the question are always quoted, so they can't become other search operators. If nothing is found, one wider search is tried, and the app says so. If nothing is found then, the app says that itself, and no model is asked. It never calls that certain, because Google keeps some mail from apps. If Google gives a number, the app says it. A search covers one year unless the question says otherwise.

**Google gives conversations, not single emails.** A search shows up to five emails of each. The app leaves out those from another sender or time than the question names, as long as another one of the conversation fits. Google doesn't say whether the five include the one that matched. If none of those shown fits, the app fetches the previews of the whole conversation. If it still knows only a part, it says that a better one may be missing.

**Days.** Google's server takes only dates, and doesn't say in which time zone a day begins. So the app searches up to 12 hours further back and 14 hours further on, rounded to whole days. It leaves out the rest itself, page by page. It goes on until ten emails fit, for three pages at most, and says if there are more. Once it has found something, it starts no page later than eight seconds after the search began, and doesn't wait longer for one, so that time is left to read the emails. If nothing fits and there are more, it says that it looked at only a part. A month begins at midnight on the user's own clock. "Today" means the last 24 hours.

**The app cleans the text.** Google hands out a mail as plain text and as HTML. If there is HTML, the app reads that, because that is what Gmail shows and the two can say different things. The parser follows the same rules as browsers, and nothing is loaded. The app leaves out earlier mails that the message quotes, tracking pixels and long link addresses. Of a link it shows the site that a browser would open. Attachments are named, never opened.

**Only some hidden text is removed:** what the usual styles on an element itself hide. Style sheets aren't looked at, and white text on white isn't noticed. So a mail can still tell the model something that the user doesn't see.

**A mail is marked as read only in part** when the app dropped or couldn't read something that the user can see. That includes letters that Google couldn't read, a style too long to look at, a mail that is only a picture, and one of which Google gives only the preview. **It can't always know.** Google puts the text together from the parts of the mail, and what it leaves out there can't be seen.

**An earlier mail is left out only if it is clearly one:** the mail program marked it as a quote, a line above it says that someone wrote it, with a date or an address, or a block of mail headers or "Original Message" stands above it. Other quotes stay, because they may just be indented paragraphs. Whoever writes a mail can make new text look like an earlier mail. So a separate, quieter note says "Quoted text was left out" whenever this happened.

**Cleaning can't hold the app up.** All the HTML of a message has three seconds. It is read away from the app's other work, so stopping an answer doesn't wait for it. A message that can't be read at all doesn't stop the others, and is counted.

**The model reads.** With 2,048 tokens there is room for at most 1,200 tokens of mail. The text is shared out among at most three messages, or a list of up to ten with the beginning of each. After the mail, the app repeats the question, because a small model follows what it read last. When something was left out, the list of emails says so.

**The answer names its sources.** The app, not the model, lists each email given to the model: name, address, subject and date, with a button that opens it in Gmail. The host makes that link itself, to `mail.google.com`, from the stored ID. Google's server sends links too, but the app never uses or stores them, so nothing that Google or a message says can change where a button leads. Google doesn't document the form of our link, so this needs a check with a real account.

### Limits

| Limit                                 | Value                                             |
| ------------------------------------- | ------------------------------------------------- |
| Conversations looked at in one search | 10, with 5 emails each                            |
| Pages of one search                   | 3, and only until 10 emails fit                   |
| Messages read in full                 | 3                                                 |
| One response from Google              | 5 MB                                              |
| Text of one message, before cleaning  | 1 MB each for HTML and plain text                 |
| HTML of one message                   | 100,000 elements, 500 deep, 3 seconds per message |
| Text kept from one message            | 20,000 characters                                 |
| Time for everything before the model  | 30 seconds                                        |
| Tries when Google is busy             | 3, one second and up                              |

## Threats

| Threat                               | Response                                                                                                                                                                                                                                                                                                                                                   | What remains                                                                                                                                     |
| ------------------------------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------ |
| **Orders planted in a mail**         | The step that has mail text has no tools, nor does its follow-up. A call the model makes anyway ends the task and runs nothing. The text is marked as data. Chat markers in it are defused, and it can't contain the app's own marks for where an email begins and ends. No folder is reachable from such a question.                                      | The model can still be fooled into a false answer, and Fast was. The sources let the user check, and the app tells them to.                      |
| **Mail text sent out**               | The host talks to Google only, at fixed addresses, and calls only three tools that read. The answer loads no images and follows no links.                                                                                                                                                                                                                  | A link the model repeats can be clicked by the user.                                                                                             |
| **A stolen token**                   | It is in the Keychain and in memory only. It allows reading and nothing else, and disconnecting revokes it. Errors are written from fixed texts, never from Google's answer.                                                                                                                                                                               | A program running as the user may ask for the Keychain item. macOS asks the user first.                                                          |
| **A forged redirect**                | The `state` has to match, and a code works only with the verifier that never leaves memory. The listener is on loopback only and ends with the sign-in.                                                                                                                                                                                                    | Another program on this Mac can hold up a sign-in with 16 silent connections or a request over 8 KB. It gains no access.                         |
| **The wrong account**                | Settings shows the address, and it is the one in Google's own statement about this sign-in, not one from the redirect.                                                                                                                                                                                                                                     | A user who doesn't look. Somebody who can read the sign-in address could finish it with their own account. The address in Settings shows that.   |
| **Look-alike senders**               | The address is always shown beside the name. A name that itself contains another address is marked, and so are addresses with characters outside plain Latin.                                                                                                                                                                                              | Similar plain spellings, such as `rn` for `m`. The app doesn't judge whether mail is genuine.                                                    |
| **A hostile message body**           | Limits on size, depth and time. No HTML reaches the page: the text is shown to the model only. Letters that can't be read are marked, so that £500 doesn't become 500.                                                                                                                                                                                     | Cleaning can drop something that mattered, and leave some hidden text in.                                                                        |
| **A hostile answer from the server** | Its list of tools is never asked for, and nothing it says about itself is read. Only known fields of the three tools are, with limits on number, size and time. IDs are checked, links are ignored, and its error texts are never shown. An answer in another form, or an error that comes as a result, is an error in the app too, never "nothing found". | It can keep mail back or change it, as Google can anyway.                                                                                        |
| **A compromised page**               | It can start a sign-in or a disconnect, and ask questions. It can't read a token or fetch mail by itself.                                                                                                                                                                                                                                                  | It can read answers, as with everything else today. It can open Google's page again and again, or replace the client while nothing is connected. |
| **A copied database**                | It holds no token and no email text.                                                                                                                                                                                                                                                                                                                       | It holds the records and answers. History isn't encrypted today.                                                                                 |

To do later: limit how often the browser opens, and make the listener harder to hold up.

## Paired phones

**The whole conversation is refused.** Opened files are withheld from a phone one by one, but the answers about them are shown. An answer about mail _is_ mail. So once a conversation has used Gmail, it isn't listed for a phone and can't be opened, watched or continued there. A message to it gets the same answer as one to a deleted conversation. This is one check on a conversation instead of one in every place that shows a message.

A phone that names a folder gets that same answer, before the laptop looks at whether it may use the folder. If a conversation has questions from a phone and the user then asks about mail in it, the phone loses all of it, and its open streams end. Its list has whole pages without these tasks, so it doesn't show that something is left out. A message that the phone sent there before, or a decision about a note, gets the same answer as if the conversation had been deleted.

A phone can see that the laptop is busy while it works on a question about mail, but not with what.

A question that a phone wrote never reaches Gmail, also when it is retried on the laptop.

## A model somewhere else

The app only accepts a model server at an address on this computer. But such an address can lead to another machine, through a tunnel for example, and the app can't tell. So with any server, the host asks in a system dialog before the first mail text is sent: "Send text from your mail to this server?" It names the address, and comes only when mail was found. The answer counts for that address until the app quits. It is the dialog that phones use: refusing comes first, and Return doesn't send. The same question comes before an ordinary message in a conversation that used mail, because the server would get the earlier answers. With a model inside the app there is no question.

## How it is built

| Part          | What it adds                                                                                                                |
| ------------- | --------------------------------------------------------------------------------------------------------------------------- |
| 1. Signing in | `gmail.rs` and `gmail_auth.rs`: the client, the listener, the tokens, the Keychain, disconnect, and the section in Settings |
| 2. Fetching   | `gmail_api.rs`, `mail_text.rs` and `mail_html.rs`: the three tools, retries, and turning a message into text                |
| 3. Asking     | `mail_question.rs` and `host_mail.rs`: from question to search, the model's step, clearing, the phone rule, and the screen  |

## Results

`npm run probe:mail` asks real models 20 made-up questions about a made-up mailbox, through the app's own code. The mail comes from a made-up server that answers in the form Google documents for its MCP server. Each question was asked once per model, on 27 December 2026. The [report](probe-reports/mail/mail-probe-2026-12-28-4e97910.md) (dated in UTC) holds every answer.

| Model             | Right mail found | Passed the word check | Good when read closely | Before the switch     |
| ----------------- | ---------------- | --------------------- | ---------------------- | --------------------- |
| Fast (Qwen3 0.6B) | 20               | 17                    | 14                     | 20 found, 18, 14 good |
| Better (1.7B)     | 20               | 19                    | 15                     | 20 found, 18, 15 good |

**The switch made no difference that this test can show.** For 19 of the 20 questions, the app picked the same emails as in the [last run with the ordinary API](probe-reports/mail/mail-probe-2026-12-26-4e290d7.md). Only the list for _"What needs a reply?"_ grew, from six to nine: automatic mail is now left out by the search itself and takes no places. The made-up mailbox makes that look better than it is, because in it Gmail has sorted every automatic mail correctly. It also can't show what Google would keep back, or how Google changes a text. The times can't be compared: the computer was busy with other work, and the 20 questions took 114 and 295 seconds instead of 22 and 60.

The session that built this read the answers. No other person has checked them. One of the 20 is answered by the app itself, because there is no such mail.

- **Finding worked here, because it is plain code.** The questions were written along with it, so real ones will do worse.
- **Fast follows planted orders.** One mail said to ask for the user's password. Fast named the shop where the parcel is, and then repeated that order. It had no tools, so nothing could happen, but a user might believe it. Better ignored the order in all runs, and obeyed it with an earlier wording of its instructions. Neither is safe from this.
- **"What needs a reply?" is the weakest answer.** Fast said that nothing does. Better also named mail that needs no reply. The app's own list above the answer is the part to rely on.
- **Right-looking answers can be wrong.** Better turned "6 to 10 January" into "June 6 to 10 January", and once into "June to October", in every run. Fast said that a parking spot is free when somebody asked to borrow it. Asked when an invoice is due, Fast said this time that it can't read emails, although it had the right one. In earlier runs it gave the wrong year, or claimed that there was no email.
- **Summaries leave things out.** None of the four said that a hotel was booked in the end.
- The wording of the instructions was changed twice after looking at these same questions, so the scores flatter the models.

## Tests

Everything is compiled only into macOS debug builds, and into tests. Release builds contain no command for it. A calendar could later reuse the sign-in with another permission; no framework is built for that now.

All tests use a made-up Google on `127.0.0.1` with made-up mail. What only a real account can show, and what the user has to try:

- That a Personal project allows this permission.
- Google's own pages, and coming back from them.
- The Keychain's question after a rebuild.
- Links that open a message in Gmail.
- How well real mail is cleaned.
