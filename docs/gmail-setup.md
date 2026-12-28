# Connecting your Gmail

Flare Desk on your Mac can read your mail through a small Google Cloud project of your own. Settings leads you through it in a few minutes, and it costs nothing. Only debug builds of the app for macOS have Gmail so far. [Reading Gmail](gmail.md) says what the app does with your mail. If Settings shows **Connect Gmail** right away, your build [carries a client](gmail-shared-client.md), and you can start with the sign-in in step 2.

**Not yet tried with a real account.** Google's pages are described as its documentation had them on 28 December 2026. Steps marked with † are ones that it doesn't fully describe.

You need:

- The Google account whose mail you want to read. If your employer or school runs it, they may have to allow this first.
- Flare Desk as a debug build on a Mac: see [Quick start](../README.md#quick-start).
- A model that answers. Send it a message without Gmail first.

## 1. Make a client at Google

In Flare Desk, open **Settings**, scroll to **Gmail (developer preview)** and choose **Open Google’s setup page**. Sign in there with the account whose mail you want to read, and check the three choices that Settings shows: a new project, **Desktop app**, and **Use this client for an AI-powered agent**. With other choices Google or Flare Desk refuses the sign-in. If you agree to Google's policy, choose **Continue**, and at the end **Download JSON**.

Google calls this a [Personal mode project](https://support.google.com/cloud/answer/15544987). Only your own account can use it, Google has nothing to review, and your sign-in doesn't end after a week. The page also turns on interfaces for Calendar, Drive and others. That gives nobody access to them.

## 2. Choose the file and sign in

1. In Settings, choose **Choose file…** or drop the file on the window. The client ID and secret go into your Mac's Keychain, and Google's sign-in page opens.
2. Check that the address starts with `https://accounts.google.com/`, and choose your account.
3. Google should ask for two things: to view your email messages and settings, and to see your email address. If there are boxes, select both. If it asks for more, cancel.†
4. Go back to Flare Desk, and check that the address in Settings is yours.
5. **Delete the file and empty the Trash.** It still holds the secret. Never put it in this repository or in a bug report.
6. Ask a first question, as described below. Only that shows whether Google lets Flare Desk read your mail. Google says that this **can take up to 10 days** to become available for an account.

**Without the file:** open **Paste the ID and secret instead**. Copy something else afterwards, because the secret is still in your clipboard. If you lost the secret, open the client under [**Google Auth Platform > Clients**](https://console.cloud.google.com/auth/clients), add a new one, and [delete the old one](#disconnecting).

macOS may ask whether Flare Desk may use its key in the Keychain, most likely after a new debug build. Choose **Allow** only if you just used Gmail in the app, and never **Always Allow**: every later program that macOS takes for this one could then read the key without asking.

## Asking

1. Start a new conversation and choose **Gmail** below the message box. It stays on for this conversation until you choose it again. A conversation uses either mail or a folder.
2. Ask in English, with a name or a word from the mail: "What did Alex say about the invoice?" You can also ask "What needs a reply?", which looks at the last two weeks of your inbox, or "What came in today?". Other questions search the last year, unless you name another time.
3. Above the answer you see what was searched and which emails the model got. **Open in Gmail** shows one in your browser.
4. Ask on: "When is it due?" uses the same emails, and "Summarise this thread" reads the whole email conversation of the first one.

**Check the answer against the emails.** The models are small and leave things out. The model gets the text of at most three emails, or the beginnings of up to ten, and the app can't always tell when something is missing. **Anyone can send you an email, and what a stranger writes can mislead the model** into a false answer. It has no tools while it reads your mail, so it can't act on such a text, but it can repeat it. Never enter a password or pay because an answer says so. In our tests the Better model did better than Fast.

**"Found no mail" isn't certain.** Google keeps some mail from apps, such as spam, confidential and encrypted mail, and doesn't always say so. Of long conversations it shows only a part. If something matters, search in Gmail itself.

**With a model server** instead of a model in the app, Flare Desk asks before it sends any text from your mail there. **Allow** counts for that server until you quit the app.

A conversation that has used your mail can't be saved as a note and isn't shown on a paired phone.

## Disconnecting

Choose **Disconnect…** in **Settings**, under **Gmail**, and then **Disconnect**. Flare Desk asks Google to end the access and deletes the key from your Mac. It also removes every answer that used your mail, and all later answers in the same conversations. Your own messages stay, and so do copies in your backups.

- If Google didn't confirm that the access ended, the app says so. Remove it yourself on Google's [connections page](https://myaccount.google.com/connections).
- If Settings says **Not disconnected completely**, the key is still in the Keychain. Choose **Delete the key** to try again. You can also open the Keychain Access app, search for `gmail` and delete the items whose name starts with `com.flarellm.desk`.
- If the answers couldn't be removed yet, free some space on your disk. The app tries again before your next question about mail and when it next opens.

To remove everything, also choose **Remove client**, and delete the project in the Google Cloud console.

**If you replace something, delete the old one.** An old client or secret keeps working until you delete it, so nobody should be able to find and use it later.

- **A new secret:** once Flare Desk works with it, disable the old one in the client under **Google Auth Platform > Clients**, and then delete it.
- **A new client:** disconnect first. Then delete the old client under **Google Auth Platform > Clients**.
- **A new project:** disconnect first. Then delete the old project in the Google Cloud console, under **IAM & Admin > Settings**. Check that nothing else uses it.

## When something goes wrong

| What you see                                                                      | What to do                                                                                                                                                                                                       |
| --------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Google doesn’t accept the client …**                                            | [Check the client](#check-the-client). Choose **Remove client**, and choose the file again or paste both. If an account is shown, you have to disconnect it first, which also removes the answers from your mail |
| **The Gmail API or the Gmail MCP API is off**                                     | Turn on both in the right project, with the links under [By hand](#by-hand-with-testing), and wait a few minutes                                                                                                 |
| **This client is for a website …**                                                | Make a new client on Google's setup page, with **Desktop app** as the type, and [delete the old one](#disconnecting)                                                                                             |
| **That isn’t the file with your Google client**                                   | Choose the JSON file that Google's setup page gave you. Its name usually starts with `client_secret`                                                                                                             |
| **The client secret is missing in this file**                                     | Google gives the secret only right after the client was made. Make a new client, or add a new secret and paste it                                                                                                |
| **Your sign-in to Gmail has ended**                                               | Choose **Sign in again**. With Testing this happens every seven days, and with any project after you change your password                                                                                        |
| **Gmail doesn't accept your sign-in**                                             | [Check the client](#check-the-client). Google gives this same answer when the mark for an AI-powered agent is missing. Then choose **Sign in again**                                                             |
| **Google didn't let Flare Desk read your mail**                                   | [Check the client](#check-the-client), and that both APIs are on. If all of that is right, try again on another day. Google says that it can take up to 10 days for an account                                   |
| **Google wants you to approve this first**                                        | Flare Desk can't show Google's question. For a private account Google says that reading needs none. For one from work or school, ask whoever runs it                                                             |
| **The administrator of your Google account doesn't let apps …**                   | Your employer or school has to allow it                                                                                                                                                                          |
| Google says that access is blocked, or `access_denied`                            | With Testing, add your address as a test user. With Personal, use the account that made the project                                                                                                              |
| **Google has to give permission to read your mail and to see your email address** | Sign in again, and allow both on Google's page                                                                                                                                                                   |
| **Say what to look for in your mail**                                             | Name a sender, a word or a subject. "Summarise this thread" works only after an answer from mail                                                                                                                 |
| **Flare Desk found no mail …**                                                    | Try another word or name. It looks for the words as you wrote them. To be sure, search in Gmail itself                                                                                                           |
| **Flare Desk looked at only a part of the results …**                             | Google has more than the app looks at for one question. Name a sender, a word or a shorter time                                                                                                                  |
| **Flare Desk couldn’t look at … conversations**                                   | Try again. If it stays, open them in Gmail itself                                                                                                                                                                |
| **Flare Desk wasn't allowed to use the Keychain**                                 | Try again and choose **Allow** when macOS asks                                                                                                                                                                   |
| Google says that the app is blocked by an administrator                           | Your employer or school has to allow it                                                                                                                                                                          |
| **The sign-in took too long**                                                     | Choose **Connect Gmail** again and finish within five minutes                                                                                                                                                    |

### Check the client

Open [**Google Auth Platform > Clients**](https://console.cloud.google.com/auth/clients), check that your project is selected at the top, and open the client.

- Its type has to be **Desktop**. A type can't be changed, so make a new client if it is another one, and [delete the old one](#disconnecting).†
- **Use this client for an AI-powered agent** has to be selected. If it isn't, select it and save. If Google doesn't let you, make a new client with it and [delete the old one](#disconnecting).

## By hand, with Testing

Use this only if Google's setup page doesn't work for you. You then have to sign in again **every seven days**.

1. Open the [Google Cloud console](https://console.cloud.google.com/), sign in with the account whose mail you want to read, and choose **New project** in the project list at the top. Make sure it is selected afterwards.
2. Turn on two things: the [Gmail API](https://console.cloud.google.com/flows/enableapi?apiid=gmail.googleapis.com) and the [Gmail MCP API](https://console.cloud.google.com/flows/enableapi?apiid=gmailmcp.googleapis.com). Check each time that your new project is selected.
3. Open **Google Auth Platform > Branding** and choose **Get started**. Enter a name and your email address.
4. As the audience, choose **External**. Finish, and agree to Google's policy.
5. Open **Audience**, and under **Test users** choose **Add users**. Enter your own Gmail address and save. Without this, Google refuses the sign-in. Leave the publishing status on **Testing**.
6. Open **Clients > Create client**. Choose **Desktop app**, enter a name, select **Use this client for an AI-powered agent**, and choose **Create**.
7. Download the client's JSON file if Google offers it, or copy the ID and the secret.† Go on with [step 2](#2-choose-the-file-and-sign-in).

When you sign in, Google warns that it hasn't checked the app. Continue only if the page shows the name of **your own project** and you have just started the sign-in in Flare Desk. Otherwise close the page.
