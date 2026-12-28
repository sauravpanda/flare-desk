# Connecting your Gmail

This guide makes a small Google Cloud project of your own, so that Flare Desk on your Mac can read your mail. It takes about ten minutes and costs nothing. Only debug builds of the app for macOS have Gmail so far. [Reading Gmail](gmail.md) says what the app does with your mail.

**Not yet tried with a real account.** The steps come from Google's documentation as read on 25 December 2026. Google changes these pages now and then, so a button may have another name. Steps marked with † are ones that Google's documentation doesn't fully describe.

**Wait before you start.** We [recommend changing how the app reaches Gmail](gmail-mcp.md) first. That needs a client marked for AI use, and these steps don't cover it yet.

You need:

- The Google account whose mail you want to read. If your employer or school runs it, they may have to allow this first.
- Flare Desk running as a debug build on a Mac. `npm run tauri dev` starts one: see [Quick start](../README.md#quick-start).
- A model that answers. In Flare Desk, open **Settings**, choose **On this device** and download one. Send it a message without Gmail first, to see that it works.

## 1. Make a project

1. Open the [Google Cloud console](https://console.cloud.google.com/) and sign in with that account.
2. Open the project list at the top and choose **New project**.
3. Give it a name, such as `Desk mail`, and choose **Create**. Make sure it is the selected project afterwards.

## 2. Turn on the Gmail API

Open [this page](https://console.cloud.google.com/apis/enableflow;apiid=gmail.googleapis.com), check that your new project is selected, and choose **Enable**. You can also find it under **APIs & Services > Library > Google Workspace > Gmail API**.

## 3. Choose who may sign in

**Recommended: Personal.** Only your own account can use the project, Google has nothing to review, and your sign-in doesn't end after a week.

1. Open the [Personal setup page](https://console.cloud.google.com/auth/overview/personal).†
2. Follow it to make a client. If it asks for the type of app, choose **Desktop app**.
3. Go to step 4, "Copy the client".

This can't be changed for a project later. If Google says that Personal can't be used with Gmail, make a new project and use Testing.

**Otherwise: Testing.** It works the same way, but you have to sign in again **every seven days**.

1. Open **Google Auth platform > Branding** and choose **Get started**. Enter a name and your email address.
2. As the audience, choose **External**. Finish, and agree to Google's policy.
3. Open **Audience**, and under **Test users** choose **Add users**. Enter your own Gmail address and save. Without this, Google refuses the sign-in.
4. Leave the publishing status on **Testing**. Don't publish the app.
5. Open **Clients > Create client**. Choose **Desktop app**, give it a name and choose **Create**. Google may ask whether the client is for an AI agent. Read what it says there and decide yourself. Two facts help: Flare Desk's own code decides what to read, and a model on your Mac then reads the text and can't act on it. Whether Google counts that as an AI tool [is still open](gmail.md#googles-rules-for-ai-tools).

## 4. Copy the client

Google now shows a **client ID**, which ends in `.apps.googleusercontent.com`, and a **client secret**.

**Google shows the secret only once.** Copy it right away. If you lose it, open the client under **Google Auth platform > Clients**, add a new secret, and disable the old one.

In Flare Desk, open **Settings** and scroll to **Gmail (developer preview)**. Enter both and choose **Save client**. They are kept in your Mac's Keychain. Don't put them in a file in this repository or in a bug report.

The secret is still in your clipboard, so copy something else afterwards. If you downloaded Google's JSON file, delete it and empty the Trash.

## 5. Connect

1. Choose **Connect Gmail**. Your browser opens Google's page.
2. Check that the address starts with `https://accounts.google.com/`, and choose your account.
3. With a project in Testing, Google warns that it hasn't checked the app. Continue only if the page shows the name of **your own project** and you have just chosen **Connect Gmail**. Otherwise close the page.
4. Google should ask for one thing: to view your email messages and settings. If it asks for more, cancel.
5. When the page says that you can close it, go back to Flare Desk. Settings shows the connected address. Check that it is yours, then close Settings.

macOS may ask whether Flare Desk may use its key in the Keychain, most likely after a new debug build. Choose **Allow** only if you just used Gmail in the app. Don't choose **Always Allow**: every later program that macOS takes for this one could then read the key without asking.

## Asking

1. Start a new conversation.
2. Choose **Gmail** below the message box. The button is there only while an account is connected. It stays on for this conversation until you choose it again. **Share folder** goes away, because a conversation uses either mail or a folder.
3. Ask in English, and use a name or a word from the mail: "What did Alex say about the invoice?"
4. Above the answer you see what was searched and which emails the model got. **Open in Gmail** shows an email in your browser.
5. Ask on: "When is it due?" uses the same emails, and "Summarise this thread" reads the whole email conversation of the first one.

You can also ask "What needs a reply?", which looks at the last two weeks of your inbox, or "What came in today?". Other questions search the last year, unless you name another time.

The model gets the text of at most three emails, or the beginnings of up to ten. The list says **Only a part of it was read** or **Quoted text was left out** where that is so.

**Check the answer against the emails.** The models are small. They leave things out, and a stranger's mail can talk them into a false answer. In our tests the Better model did better than Fast. Never enter a password or pay because an answer says so.

If you use a model server instead of a model in the app, Flare Desk asks before it sends any text from your mail there. **Don’t Allow** ends the question without an answer. **Allow** counts for that server until you quit the app.

A conversation that has used your mail can't use a folder, can't be saved as a note, and isn't shown on a paired phone. The phone can see only that the laptop is busy.

## Disconnecting

Choose **Disconnect…** in **Settings**, under **Gmail**, and then **Disconnect**. Flare Desk asks Google to end the access and deletes the key from your Mac. It also removes every answer that used your mail, and all later answers in the same conversations. Your own messages stay. Copies in your backups are not removed.

The app says whether Google ended the access. If Google didn't confirm it, remove the access yourself on Google's [connections page](https://myaccount.google.com/connections).

If Settings says **Not disconnected completely**, the key is still in the Keychain. Choose **Delete the key** to try again. You can also open the Keychain Access app, search for `gmail` and delete the items whose name starts with Flare Desk's ID, `com.flarellm.desk`.

If the app says that the answers couldn't be removed yet, free some space on your disk. It tries again before your next question about mail and when it next opens.

To remove everything, also choose **Remove client**, and delete the project in the Google Cloud console.

## When something goes wrong

| What you see                                            | What to do                                                                                                                                                                                         |
| ------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Google doesn't accept this client ID and secret**     | Check that the client is a **Desktop app**. Choose **Remove client**, and enter both again. If an account is shown, you have to disconnect it first, which also removes the answers from your mail |
| **The Gmail API is off**                                | Repeat step 2 with the right project, and wait a few minutes                                                                                                                                       |
| **Your sign-in has ended**                              | Choose **Sign in again**. With Testing this happens every seven days, and with any project after you change your password                                                                          |
| Google says that access is blocked, or `access_denied`  | With Testing, add your address as a test user. With Personal, use the account that made the project                                                                                                |
| **Google has to give permission to read mail**          | On Google's page, allow the app to view your email messages and settings. Choose **Connect Gmail** again                                                                                           |
| **Say what to look for in your mail**                   | Name a sender, a word or a subject. "Summarise this thread" works only after an answer from mail                                                                                                   |
| **Flare Desk found no mail …**                          | Try another word or name. It looks for the words as you wrote them                                                                                                                                 |
| **Flare Desk wasn't allowed to use the Keychain**       | Try again and choose **Allow** when macOS asks                                                                                                                                                     |
| Google says that the app is blocked by an administrator | Your employer or school has to allow it                                                                                                                                                            |
| **The sign-in took too long**                           | Choose **Connect Gmail** again and finish within five minutes                                                                                                                                      |
