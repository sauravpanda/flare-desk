# Connecting your Gmail

This guide makes a small Google Cloud project of your own, so that Flare Desk on your Mac can read your mail. It takes about ten minutes and costs nothing. Only debug builds of the app for macOS have Gmail so far. [Reading Gmail](gmail.md) says what the app does with your mail.

**Not yet tried with a real account.** The steps come from Google's documentation as read on 27 December 2026. Google changes these pages now and then, so a button may have another name. Steps marked with † are ones that Google's documentation doesn't fully describe.

You need:

- The Google account whose mail you want to read. If your employer or school runs it, they may have to allow this first.
- Flare Desk running as a debug build on a Mac. `npm run tauri dev` starts one: see [Quick start](../README.md#quick-start).
- A model that answers. In Flare Desk, open **Settings**, choose **On this device** and download one. Send it a message without Gmail first, to see that it works.

## 1. Make a project and a client

**Recommended: Google's quick setup.** One page makes the project, turns on what is needed and makes the client. Only your own account can use it, Google has nothing to review, and your sign-in doesn't end after a week.

1. Open [Google's quick setup for a desktop app](https://console.cloud.google.com/auth/overview/personal?apis=ws,wsmcp,tasksmcp&clientType=desktop&isAgent=true) and sign in with the account whose mail you want to read.
2. Under **Select Project**, choose **Create a new project** and give it a name, such as `Desk mail`.
3. Enter a name for the client, such as `Flare Desk`.
4. **Application type has to be Desktop app.** Google's usual quick setup has **Web application** selected, and Flare Desk can't sign in with that. If you see a field for **Authorized redirect URIs**, you have the wrong type.
5. **Use this client for an AI-powered agent has to be selected.** Google's mail server refuses every other client.
6. Read Google's policy. If you agree, select the box for it and choose **Continue**.
7. Go on with step 2 right away, because Google shows the secret only once.

The page turns on Google's interfaces for Calendar, Drive and other services too. That gives nobody access to them. Access comes only from signing in, and Flare Desk asks only to read mail and to see your email address.

**Otherwise: by hand, with Testing.** Use this only if the quick setup doesn't work for you. You then have to sign in again **every seven days**.

1. Open the [Google Cloud console](https://console.cloud.google.com/), sign in with that account, and choose **New project** in the project list at the top. Make sure it is selected afterwards.
2. Turn on two things: the [Gmail API](https://console.cloud.google.com/flows/enableapi?apiid=gmail.googleapis.com) and the [Gmail MCP API](https://console.cloud.google.com/flows/enableapi?apiid=gmailmcp.googleapis.com). Check each time that your new project is selected.
3. Open **Google Auth Platform > Branding** and choose **Get started**. Enter a name and your email address.
4. As the audience, choose **External**. Finish, and agree to Google's policy.
5. Open **Audience**, and under **Test users** choose **Add users**. Enter your own Gmail address and save. Without this, Google refuses the sign-in. Leave the publishing status on **Testing**.
6. Open **Clients > Create client**. Choose **Desktop app**, enter a name, select **Use this client for an AI-powered agent**, and choose **Create**.

## 2. Copy the client

Google now shows a **client ID**, which ends in `.apps.googleusercontent.com`, and a **client secret**.

**Google shows the secret only once.** Copy it right away. If you lose it, open the client under **Google Auth Platform > Clients**, add a new secret, and [delete the old one](#disconnecting).

In Flare Desk, open **Settings** and scroll to **Gmail (developer preview)**. Enter both and choose **Save client**. They are kept in your Mac's Keychain. Don't put them in a file in this repository or in a bug report.

The secret is still in your clipboard, so copy something else afterwards. If you downloaded Google's JSON file, delete it and empty the Trash.

## 3. Check the client

Open [**Google Auth Platform > Clients**](https://console.cloud.google.com/auth/clients), check that your project is selected at the top, and open the client.

- Its type has to be **Desktop**. A type can't be changed, so make a new client if it is another one, and [delete the old one](#disconnecting).†
- **Use this client for an AI-powered agent** has to be selected. If it isn't, select it and save. If Google doesn't let you, make a new client with it and [delete the old one](#disconnecting).

## 4. Connect

1. Choose **Connect Gmail**. Your browser opens Google's page.
2. Check that the address starts with `https://accounts.google.com/`, and choose your account.
3. With a project in Testing, Google warns that it hasn't checked the app. Continue only if the page shows the name of **your own project** and you have just chosen **Connect Gmail**. Otherwise close the page.
4. Google should ask for two things: to view your email messages and settings, and to see your email address. If there are boxes, select both. If it asks for more, cancel.†
5. When the page says that you can close it, go back to Flare Desk. Settings shows the connected address. Check that it is yours, then close Settings.
6. Ask a first question, as described below. Only that shows whether Google lets Flare Desk read your mail. Google says that this **can take up to 10 days** to become available for an account.

macOS may ask whether Flare Desk may use its key in the Keychain, most likely after a new debug build. Choose **Allow** only if you just used Gmail in the app. Don't choose **Always Allow**: every later program that macOS takes for this one could then read the key without asking.

## Asking

1. Start a new conversation.
2. Choose **Gmail** below the message box. The button is there only while an account is connected. It stays on for this conversation until you choose it again. **Share folder** goes away, because a conversation uses either mail or a folder.
3. Ask in English, and use a name or a word from the mail: "What did Alex say about the invoice?"
4. Above the answer you see what was searched and which emails the model got. **Open in Gmail** shows an email in your browser.
5. Ask on: "When is it due?" uses the same emails, and "Summarise this thread" reads the whole email conversation of the first one.

You can also ask "What needs a reply?", which looks at the last two weeks of your inbox, or "What came in today?". Other questions search the last year, unless you name another time.

The model gets the text of at most three emails, or the beginnings of up to ten. The list says **Only a part of it was read** or **Quoted text was left out** where that is so. Flare Desk can't always tell, because Google hands out a finished text.

**"Found no mail" isn't certain.** Google keeps some mail from apps: spam, confidential and encrypted mail, and mail that looks suspicious to it. It doesn't always say so. If something matters, search in Gmail itself. Of a long conversation, a search shows Flare Desk only up to five emails. If none of them fits, it looks at the others too. If one does, a better one may be missing, and the app says so.

**Check the answer against the emails.** The models are small. They leave things out. **Anyone can send you an email, and what a stranger writes can mislead the model** into a false answer. The model has no tools while it reads your mail, so it can't act on such a text, but it can repeat it. In our tests the Better model did better than Fast. Never enter a password or pay because an answer says so.

If you use a model server instead of a model in the app, Flare Desk asks before it sends any text from your mail there. **Don’t Allow** ends the question without an answer. **Allow** counts for that server until you quit the app.

A conversation that has used your mail can't use a folder, can't be saved as a note, and isn't shown on a paired phone. The phone can see only that the laptop is busy.

## Disconnecting

Choose **Disconnect…** in **Settings**, under **Gmail**, and then **Disconnect**. Flare Desk asks Google to end the access and deletes the key from your Mac. It also removes every answer that used your mail, and all later answers in the same conversations. Your own messages stay. Copies in your backups are not removed.

The app says whether Google ended the access. If Google didn't confirm it, remove the access yourself on Google's [connections page](https://myaccount.google.com/connections).

If Settings says **Not disconnected completely**, the key is still in the Keychain. Choose **Delete the key** to try again. You can also open the Keychain Access app, search for `gmail` and delete the items whose name starts with Flare Desk's ID, `com.flarellm.desk`.

If the app says that the answers couldn't be removed yet, free some space on your disk. It tries again before your next question about mail and when it next opens.

To remove everything, also choose **Remove client**, and delete the project in the Google Cloud console.

**If you replace something, delete the old one.** An old client or secret keeps working until you delete it, so nobody should be able to find and use it later.

- **A new secret:** once Flare Desk works with it, disable the old one in the client under **Google Auth Platform > Clients**, and then delete it.
- **A new client:** disconnect first. Then delete the old client under **Google Auth Platform > Clients**.
- **A new project:** disconnect first. Then delete the old project in the Google Cloud console, under **IAM & Admin > Settings**. Check that nothing else uses it.

## When something goes wrong

| What you see                                                                      | What to do                                                                                                                                                                                                                    |
| --------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Google doesn't accept this client ID and secret**                               | Check the ID and the secret, and that the client is a **Desktop app**. Choose **Remove client**, and enter both again. If an account is shown, you have to disconnect it first, which also removes the answers from your mail |
| **The Gmail API or the Gmail MCP API is off**                                     | Turn on both in the right project, with the links under "by hand" in step 1, and wait a few minutes                                                                                                                           |
| **Your sign-in to Gmail has ended**                                               | Choose **Sign in again**. With Testing this happens every seven days, and with any project after you change your password                                                                                                     |
| **Gmail doesn't accept your sign-in**                                             | [Check the client](#3-check-the-client). Google gives this same answer when the mark for an AI-powered agent is missing. Then choose **Sign in again**                                                                        |
| **Google didn't let Flare Desk read your mail**                                   | [Check the client](#3-check-the-client), and that both APIs are on. If all of that is right, try again on another day. Google says that it can take up to 10 days for an account                                              |
| **Google wants you to approve this first**                                        | Flare Desk can't show Google's question. For a private account Google says that reading needs none. For one from work or school, ask whoever runs it                                                                          |
| **The administrator of your Google account doesn't let apps …**                   | Your employer or school has to allow it                                                                                                                                                                                       |
| Google says that access is blocked, or `access_denied`                            | With Testing, add your address as a test user. With Personal, use the account that made the project                                                                                                                           |
| **Google has to give permission to read your mail and to see your email address** | Sign in again, and allow both on Google's page                                                                                                                                                                                |
| **Say what to look for in your mail**                                             | Name a sender, a word or a subject. "Summarise this thread" works only after an answer from mail                                                                                                                              |
| **Flare Desk found no mail …**                                                    | Try another word or name. It looks for the words as you wrote them. To be sure, search in Gmail itself                                                                                                                        |
| **Flare Desk looked at only a part of the results …**                             | Google has more than the app looks at for one question. Name a sender, a word or a shorter time                                                                                                                               |
| **Flare Desk couldn’t look at … conversations**                                   | Try again. If it stays, open them in Gmail itself                                                                                                                                                                             |
| **Flare Desk wasn't allowed to use the Keychain**                                 | Try again and choose **Allow** when macOS asks                                                                                                                                                                                |
| Google says that the app is blocked by an administrator                           | Your employer or school has to allow it                                                                                                                                                                                       |
| **The sign-in took too long**                                                     | Choose **Connect Gmail** again and finish within five minutes                                                                                                                                                                 |
