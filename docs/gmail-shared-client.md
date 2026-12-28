# A Google client for everyone

Without a Google client in the app, every user has to [make their own](gmail-setup.md). A build can carry one instead. Then **Connect Gmail** in Settings is all they need. There is no such client yet. This page says how a build gets one, and what Google asks of its owner first.

Google's pages were read on 28 December 2026. This is a reading by a developer, not legal advice.

## Giving a build a client

Set both variables when building:

| Variable                     | Value                                                               |
| ---------------------------- | ------------------------------------------------------------------- |
| `FLARE_GOOGLE_CLIENT_ID`     | The ID of a desktop client, ending in `.apps.googleusercontent.com` |
| `FLARE_GOOGLE_CLIENT_SECRET` | Its secret                                                          |

- **Never commit them.** Google's [terms](https://developers.google.com/terms) say: "Developer credentials may not be embedded in open source projects." They belong in the secret store of whatever makes the builds.
- With neither, the app leads the user through making a client. With only one, or an ID in another form, Gmail is off, and the terminal says why.
- A user's own client in the Keychain is used first. Settings offers to set one, folded away under **Connect Gmail**. After **Remove client**, the build's is used.
- A sign-in works only with the client that it was made with. With a build that carries another client, Settings asks the user to sign in again. With one that carries none, they have to disconnect, which also removes the answers from their mail.
- Gmail is still in debug builds for macOS only. This doesn't change that.

**Anyone can read the secret out of the finished app.** Google expects that of desktop apps: it is ["obviously not treated as a secret"](https://developers.google.com/identity/protocols/oauth2#installed). The sign-in is protected by PKCE and the listener on this Mac. But somebody could make another app that passes for this one on Google's page, or use up its quota.

## What the owner needs for Google's review

The app asks for `gmail.readonly`, which is a [restricted scope](https://developers.google.com/workspace/gmail/api/auth/scopes). Until the review is passed, users see a warning, and only [100 people](https://support.google.com/cloud/answer/13463817) can ever sign in. That count belongs to the project and can't be reset.

- **A project of its own**, for External users and in production. A [Personal mode](https://support.google.com/cloud/answer/15544987) project can't be changed into one. It needs the Gmail API and the Gmail MCP API, and a desktop client marked for an AI-powered agent.
- **A domain and a homepage** ([requirements](https://support.google.com/cloud/answer/13464321)). The homepage is on a domain that the owner has verified in Search Console, says what the app does, and links to the privacy policy.
- **A privacy policy** on the same domain. It says how the app reads, uses, stores and shares Google data. The app or its website also has to state that it follows the [Limited Use](https://developers.google.com/workspace/workspace-api-user-data-developer-policy) rules, and a help page has to say how users delete their data.
- **Correct branding**: name, support address, and contacts who answer. This part [typically takes 2–3 business days](https://developers.google.com/identity/protocols/oauth2/production-readiness/restricted-scope-verification).
- **A reason for the scope**, and why a narrower one wouldn't do. Searching needs `gmail.readonly`: `gmail.metadata` gives no text and [can't be used to search](https://developers.google.com/workspace/gmail/api/reference/rest/v1/users.messages/list).
- **A video** that shows the whole sign-in, with the client ID, and what the app does with the mail.
- **A use that Google allows.** The [policy](https://developers.google.com/workspace/workspace-api-user-data-developer-policy) lists mail programs, backups, reporting, and apps that improve working with email, "providing generative AI summaries" among them. Answering questions about mail seems to fit the last one. Google decides.
- **Time.** Google says that the review can take several weeks.

The two open points about [encrypting the history and an end date](gmail.md#googles-rules-for-ai-tools) have to be settled first. The policy asks for data to be encrypted where it is stored, and for protection against prompt injection.

**One quota for everyone.** The Standard tier allows a _project_ 5,000 requests a day. That is about [200 ordinary questions](gmail.md#googles-rules-for-ai-tools) a day for all users together. A shared client needs a higher quota soon.

## The security assessment

An independent assessor checks the app every year (CASA). Google charges nothing for it. The price is [between the owner and the assessor](https://support.google.com/cloud/answer/13463817).

**Whether this app needs one is unknown.** Mail goes straight from Google to the user's Mac, and the project has no server. Google's pages say different things:

| Page                                                                                                                                  | Who needs it                                                                                               |
| ------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------- |
| [Restricted scope review](https://developers.google.com/identity/protocols/oauth2/production-readiness/restricted-scope-verification) | Apps with "the ability to access data from or through a third-party server"                                |
| [Gmail scopes](https://developers.google.com/workspace/gmail/api/auth/scopes)                                                         | Whoever stores the data on servers, "(or transmit)"                                                        |
| [Security assessment](https://support.google.com/cloud/answer/13465431)                                                               | Applications with restricted scopes, with no exception named                                               |
| [Data policy](https://developers.google.com/workspace/workspace-api-user-data-developer-policy)                                       | Following CASA is required for restricted scopes. An assessment "may" be, depending on the number of users |

None of the pages read says that an app that keeps mail on the device is exempt. Also open:

- Does it count as a server if the user chooses a model server, which may be on another computer? The app can't tell, and asks before it sends mail there.
- Does a paired phone count? It gets no conversation that used mail.
- What does an assessment cost, and which level would apply? Google names no price, and says that it depends on the number of users and other signals.
- May the client be in builds of an app whose source is open, if it isn't in the source? The terms name only the project.

Only Google can answer these, during the review. The owner should ask before promising a date.
