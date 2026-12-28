# Gmail through Google's MCP server

**Decided on 27 December 2026, and built.** The app reads Gmail through Google's MCP server and no longer uses the ordinary API. [Reading Gmail](gmail.md) describes how it works. This page keeps the reasons, and what only a real account can show. "Today" and "now" below mean the app before the switch.

All of Google's pages were read on 27 December 2026, without signing in. Each section separates what **Google says** from what **we infer**. This is a reading by a developer, not legal advice.

## Why switch

- From 1 February 2027, Google's rule covers a tool that "systematically retrieves user data for […] querying by an AI model". That wording was added on 21 December, and it is close to what this app does.
- Google's server is open to private Gmail accounts, free at our size, and works with the read-only permission we already ask for.
- The app can call it with its own code. The model still gets no tools.
- No account is connected yet, so the user would set everything up only once.

The price: we lose some headers, the original form of most messages, and the simplest way to learn the account's address. See [Fit](#4-fit).

## 1. Terms

**Google says**

- A tool "must use a Google MCP" if it "is or is driven by" an AI agent, harness or model, or fetches data as quoted above. Nobody may "obfuscate" a tool to avoid the rule ([addendum](https://workspace.google.com/terms/ai-tools), changed on 21 December 2026; [earlier version](https://workspace.google.com/terms/ai-tools-20261124/)).
- The addendum takes effect on 1 February 2027 ([usage tiers](https://developers.google.com/workspace/guides/quota-usage-tiers)). "Technical enforcement" begins the same day ([announcement](https://workspaceupdates.googleblog.com/2026/11/mcp-servers-cli-standardized-usage-tiers-now-available.html)). The one effect that Google describes is that such tools get only the Standard limits on the ordinary API.
- The exception for internal use needs a Workspace organization and its administrator.
- Google may suspend access without notice if it reasonably believes that its [API terms](https://developers.google.com/terms) are broken.
- Gmail's MCP server has been generally available since 24 November 2026. It is no longer a preview ([release notes](https://developers.google.com/workspace/gmail/release-notes)).

**We infer**

- The rule probably covers this app. The model doesn't drive it, but the app fetches mail so that a model can answer questions about it. Whether fetching on request is "systematic" is open. No page makes an exception for open source, for personal use or for a model on the user's own computer.
- Using Google's server settles _this_ rule. The rule is about the way in, not about who picks the calls.

**Rules that stay the same with either way in**

| Rule                                                                                                                                                                                                              | Where we stand                                                                                                                                                                               |
| ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| No permanent copies, nothing kept after disconnecting, no training or evaluation ([policy](https://developers.google.com/workspace/workspace-api-user-data-developer-policy), addendum)                           | Unchanged. How long answers and records may stay is [still open](gmail.md#googles-rules-for-ai-tools)                                                                                        |
| Protection against planted orders: Google's Model Armor, or our own if we document it so that users can accept the risk ([security guide](https://developers.google.com/workspace/guides/configure-mcp-security)) | Our own: the model has no tools while it reads. The [threats](gmail.md#threats) and the guide describe what remains. The app says so too, before connecting and with each answer             |
| User data is encrypted where it is stored (policy)                                                                                                                                                                | **Possibly a gap.** The sign-in key is in the Keychain, but the app doesn't encrypt its history, which holds answers and records. The policy doesn't say whether an encrypted disk is enough |
| Google's review of a public app that reads mail                                                                                                                                                                   | Not needed while each user makes their own [Personal project](https://support.google.com/cloud/answer/15549945). A client shared by all users would need it                                  |
| No client ID or secret in an open source project (API terms)                                                                                                                                                      | Met. Each user enters their own                                                                                                                                                              |

## 2. Access

**Google says**

- Private accounts can use it. The [approval guide](https://developers.google.com/workspace/guides/mcp-elicitation) has rules for "Personal Google Accounts, such as @gmail.com accounts": reading and searching run "without confirmation" and without results being withheld.
- The [setup guide](https://developers.google.com/workspace/gmail/api/guides/configure-mcp-server) has a quick way for personal use. One page makes a Personal project, turns on the APIs and MCP services, and creates the client. A desktop app is one of the choices. It needs no review.
- The client must be marked **Use this client for an AI-powered agent**. The quick way has this selected already. Other clients are refused.
- [`search_threads`](https://developers.google.com/workspace/gmail/api/reference/mcp/tools_list/search_threads), [`get_thread`](https://developers.google.com/workspace/gmail/api/reference/mcp/tools_list/get_thread) and [`get_message`](https://developers.google.com/workspace/gmail/api/reference/mcp/tools_list/get_message) each accept `gmail.readonly` alone. Tools that change something need other permissions.
- The Standard tier is free, needs no billing account, and never produces a charge. Above a limit, requests are slowed down or refused ([quotas](https://developers.google.com/workspace/gmail/api/guides/quotas)).

| What                             | Counts as requests | Units      |
| -------------------------------- | ------------------ | ---------- |
| One search                       | 10                 | 700        |
| One conversation                 | 1                  | 110        |
| One message                      | 1                  | 60         |
| **Limit a day, for a project**   | **5,000**          | –          |
| **Limit a minute, for one user** | –                  | **15,000** |

**We infer**

- Setup is about the same work as now, or less: the separate step to turn on the Gmail API goes away.
- Access can stay read-only, with one addition for the account's address. See [Fit](#4-fit).
- One question would need at most two searches, one conversation and three messages: 24 requests and 1,690 units. That leaves room for about 200 questions a day and eight a minute. Failed tries count too.

## 3. Privacy

**Google says**

- For both ways in, Google may monitor use of its APIs to "ensure quality, improve Google products and services", and check that the terms are kept (API terms).
- Search leaves out mail that is spam, confidential, encrypted or suspicious, and mail that its "live prompt-injection detection" flagged. It gives a count, but that can be too low.
- Model Armor is a separate service that the project's owner can turn on. With its logging on, it "logs the entire payload".
- Detailed access logs for Google _Cloud's_ MCP servers are [off by default](https://docs.cloud.google.com/mcp/audit-logging).

**We infer**

- Nothing new leaves the Mac except the MCP request around the search, and the mark that an AI tool is asking. The search words and message IDs go to Google today as well, and the mail is already there. The user's full question, the model's text and the answers still stay on the Mac.
- What is new is on Google's side: it checks results for planted orders before it hands them out.

**Not found:** a page that says how long Google keeps the searches and results of this server for a private account, or that rules out using them. We also found no such promise for the ordinary API, so this is no reason to prefer either.

## 4. Fit

**The app can call the tools itself.** Google documents plain HTTPS requests with a tool's name and arguments. The current protocol version is [stateless](https://docs.cloud.google.com/mcp/overview), so there is no session to keep. The app would hold a fixed list of three tools, and never pass the server's tool list to the model. The server has some 30 tools, including ones that send mail. Two things keep those out of reach: the read-only permission, and our fixed list.

There are two addresses. `/mcp/v1self` doesn't offer the tools that send or forward mail, so we would use that one. Google recommends the other, `/mcp/v1`, for apps that can show its approval questions. For a private account that makes no difference to reading. An account run by an employer or school may get fewer results.

| What we rely on                        | With Google's server                                                                                                                                                                                  |
| -------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Message and conversation IDs           | Yes                                                                                                                                                                                                   |
| Search with Gmail's operators          | Yes. It returns conversations with up to five messages each, not single messages. Google doesn't say whether those five include the one that matched                                                  |
| Sender, subject, preview, labels       | Yes, already in the search result. So "What needs a reply?" would need one search instead of up to 21 requests                                                                                        |
| Date when Gmail got the message        | Probably. There is a field for it, but the page doesn't say when it is filled. The other date may be the sender's                                                                                     |
| HTML for our own cleaning              | Yes, as one text beside the plain text. Google doesn't say whether it changes the HTML                                                                                                                |
| The original message                   | **Mostly no.** Only for mail without attachments, inline images or other parts                                                                                                                        |
| Knowing that a part couldn't be read   | **Partly lost.** We would get one finished text, and couldn't see what Google left out. "Read only in part" would be shown less often than it should                                                  |
| Headers that mark newsletters          | **No.** Gmail's own categories, such as Promotions, can replace them in part                                                                                                                          |
| The account's address                  | **Gmail's server has no tool for it.** The app would also ask for the [`email` permission](https://developers.google.com/identity/openid-connect/openid-connect), which gives the address and no mail |
| Size limits                            | Ours stay. No page names a limit on Google's side                                                                                                                                                     |
| Signing in, signing out, ending access | The same sign-in service, so our code should stay                                                                                                                                                     |
| Opening an email in Gmail              | Better. Each message comes with a documented link, where we build one ourselves today. The app has to check that it leads to Gmail                                                                    |

**What happens to our code** (estimates, without tests: 300 to 500 changed lines out of about 3,700)

| Part                                                                       | Change                                                                       |
| -------------------------------------------------------------------------- | ---------------------------------------------------------------------------- |
| Keychain, disconnect, clearing answers, the phone rule, the screens        | Stays                                                                        |
| From question to search, cleaning HTML, quotes and links, the model's step | Stays, apart from choosing a message within a conversation and "newsletters" |
| Signing in (`gmail_auth.rs`)                                               | Small: one more permission, and the address comes from the sign-in           |
| Fetching (`gmail_api.rs`, 185 lines)                                       | Rewritten                                                                    |
| Taking a message apart (about 130 of the 515 lines in `mail_text.rs`)      | Goes                                                                         |
| Tests with a made-up Google, the setup guide, and the run with real models | Reworked and repeated. The tests are likely more work than the app's code    |

It fits in one pull request. We wouldn't keep both ways in: that would be twice the code to check, and the old one may break the rules in five weeks.

Google's [command-line tool](https://developers.google.com/workspace/guides/workspace-cli) is allowed as well. It would add a program from outside that holds its own sign-in, so it fits worse.

## 5. What only a real account can show

- Where the server puts a tool's result, and what its refusals look like. The app takes both forms that the protocol allows.
- That the server accepts a Personal project, a desktop client and only the read-only permission together. Google documents each of them, but shows no example with all three.
- Whether the HTML arrives unchanged, and how well our cleaning works on it.
- Which messages of a conversation a search returns, and which date they carry.
- How often search leaves out mail that the user can see in Gmail, and whether it says so.
- How long answers take.
- What Google's page shows when the app asks for both permissions.
- What "technical enforcement" does to an app that stays with the ordinary API. That shows only after 1 February.

## What was built

- Three tools, fixed in the code: `search_threads`, `get_thread` and `get_message`, at `https://gmailmcp.googleapis.com/mcp/v1self`. The app never asks which tools there are.
- The permissions `gmail.readonly` and `openid email`, no more and no less. `openid` is what makes Google send the address with the sign-in.
- The address comes from that sign-in, so it needs no request to Gmail.
- The app builds its own link to an email instead of using Google's. Then there is nothing to check.
- Dates in a search are written as `2026/12/27`, the only form that Google documents for this server.
- The app says when Google kept something back, and never calls "nothing found" certain.
- A client without the mark gets the same answer as an ended sign-in, so the message names both.

**What would change our mind**

- Google says in writing that an app like this one may keep using the ordinary API. Then staying is better, because it gives us the original message and all headers.
- The server refuses the read-only permission or a private account, or asks for more access. Then we stop and don't connect. More access isn't worth it.
- Search hides ordinary mail without saying so, or the HTML comes changed so much that answers get worse. Then we would rather leave Gmail out than give wrong answers.
