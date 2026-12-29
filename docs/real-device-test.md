# Testing the phone companion on a real iPhone

One sitting, from the first Tailscale check to undoing everything. Do the parts in order: each uses what the one before set up. **Nobody has run this yet.** If a command or a text differs from what is written here, that is a result too, so write it down.

The laptop is called `studio` here and its address is `https://studio.yak-bebop.ts.net:7443`. Use your own, but **write neither down in anything public**: no names, addresses, logins, device names or pairing codes.

**⚠ Changes something** marks each step that changes your Mac, phone or Tailscale account. [Undoing everything](#h-undo-everything) says how to take each one back. One can't be taken back: see [A2](#a2-decide-about-the-public-name).

## What you need

- A Mac with this repository, Node, Xcode and Tailscale, and a user account that can sign apps in Xcode.
- An iPhone with iOS 16 or later, which Tailscale needs, its cable, Tailscale, and a cellular connection. Both devices are signed in to the same tailnet.
- **A phone whose Flare Desk data you can lose.** Part G deletes the app. If Flare Desk is already on it, its conversations and models go too. To keep them, skip part G.
- For two of the checks, a second computer on the tailnet. Skip them if you have none.
- About 25 minutes in which the phone only has to stay on, for the two runs in part B.

Keep a copy of the [results table](#results) open and fill it in as you go. For anything unexpected, take a screenshot, but check it for names before you share it.

## A. Prepare

### A1. Record what is there

1. Use an up-to-date `main` that includes [#87](https://github.com/sauravpanda/flare-desk/pull/87), sending from the phone. Note the date, the commit (`git rev-parse HEAD`), and the versions of macOS, iOS, Xcode and Tailscale on both devices.
2. Run these and keep the output, privately. Part H compares with it.

   ```sh
   tailscale serve status
   tailscale funnel status
   ```

If port 7443 is already listed, stop: something else uses it.

### A2. Decide about the public name

**⚠ Changes something, and can't be undone.** Serve needs HTTPS certificates. Each certificate puts the laptop's full Tailscale name in a public log **for good**.

Follow [step 1 of the setup guide](phone-companion-setup.md#1-give-the-laptop-a-neutral-name-first) first: give the laptop a neutral name, and check the tailnet's own name. If you don't want that name to be public, stop here. Nothing below works without it.

### A3. Prepare the tools

**⚠ Changes something:** adds a Rust target, and sets the Rust version for this folder.

The app needs Rust 1.94 or newer. `rustup toolchain list` shows what you have. With 1.100.1, for example:

```sh
rustup target add aarch64-apple-ios --toolchain 1.100.1
rustup override set 1.100.1
npm ci
```

### A4. Build for the iPhone and install

**⚠ Changes something:** registers the phone with your Apple developer team, turns on Developer Mode on the phone, and installs a test build. It replaces a Flare Desk that is already there and keeps its data, but the older app may not open that data again.

1. Connect the iPhone and unlock it. If iOS asks whether to trust the computer, agree.
2. Build. The team ID is in Xcode's account settings.

   ```sh
   APPLE_DEVELOPMENT_TEAM=<your team ID> npm run tauri ios build -- --debug --target aarch64 --export-method debugging
   ```

3. Install the `.ipa` it names, in Xcode under **Window → Devices and Simulators**, or with:

   ```sh
   xcrun devicectl device install app --device <the phone's name> "<path to the .ipa>"
   ```

4. If iOS asks for Developer Mode, turn it on under **Settings → Privacy & Security**. The phone restarts.
5. Open the app and finish its first setup. No model is needed on the phone.

**Expect:** the app opens, and a switch under the header says "On this phone" and "On my laptop".

Don't use `tauri ios dev`: it loads the page from the Mac, so part E would test that instead.

## B. Tailscale Serve, with the probe

This settles [task 1](device-pairing.md#tasks) of the design. No app is involved. The [setup guide](phone-companion-setup.md) explains each check in more detail.

### B1. Publish the probe

**⚠ Changes something:** publishes a test server to your tailnet until you press Ctrl+C.

1. In one terminal: `node scripts/serve-probe.mjs`
2. In a second: `tailscale serve --https=7443 http://127.0.0.1:47616`

**Expect:** `Available within your tailnet:`. If it says `Available on the internet:`, press Ctrl+C at once: that is Funnel.

### B2. Ten minutes on Wi-Fi, ten on cellular

1. On the phone, open the address in Safari. Keep the page in front and the screen on until it says `finished`.
2. **⚠ Changes something:** turn Wi-Fi off on the phone, load the page again and do the same. Turn Wi-Fi on afterwards.

**Expect,** both times: `received: 600`, `missing: 0`, `Arriving one by one`, `valid: yes`, and `tailscale-user-login: present`.

**Write down** both Events blocks. If one fails, run it again. If it fails twice, live updates need another method, but go on.

### B3. Slow uploads

A phone's message may take up to 10 seconds to arrive. This shows whether Serve passes it on as it comes or holds it until it is complete.

```sh
node scripts/serve-probe.mjs --upload-to http://127.0.0.1:47616
node scripts/serve-probe.mjs --upload-to https://studio.yak-bebop.ts.net:7443
```

**Expect** `Passed on as it arrived` from the first, which doesn't go through Serve. If it says anything else, the second result means nothing.

**Write down** both verdicts and both `milliseconds`. Neither verdict of the second is a failure: we don't know which it will be. If it can't connect, try it from a second computer.

### B4. A forged login

Only with a second computer. On it:

```sh
curl -H 'Tailscale-User-Login: forged@example.invalid' https://studio.yak-bebop.ts.net:7443/identity
```

**Expect** no `FORGED VALUE`. If it appears, stop and report it.

### B5. Stop the probe

Press Ctrl+C in both terminals, `tailscale serve` first. Open the address on the phone again. **Expect** that it doesn't load.

## C. Turn on phone access and pair

### C1. Start the test app on the Mac

**⚠ Changes something:** makes a data folder of its own, a key in your login keychain, and downloads a model if you choose one.

Quit Flare Desk if it is open. Then:

```sh
FLARE_DESK_PHONE_ACCESS=1 npm run tauri dev -- --no-watch --config '{"identifier":"com.flarellm.desk.test"}'
```

**The `--config` part matters.** It gives this app its own data, so the phone sees none of your real conversations and your installed app's data stays as it is. **Expect** an empty conversation list. If you see your own conversations, quit.

Finish the first setup with a model or server, and ask something to check that it answers.

### C2. Turn on phone access

**⚠ Changes something:** publishes the app to your tailnet, also after a restart, until you turn it off.

1. **Settings → Phones → Set up phone access.** Run the command it shows, paste the address that prints, and choose **Turn on phone access**.
2. On the phone, open the address with `/v1/tasks` at the end in Safari.

**Expect:** the laptop says "Phones can connect at" your address. Safari shows "This phone is not paired with this laptop." and nothing else about it. **Write down** whether macOS or iOS asked about the local network at any time today. Neither should.

### C3. Pair three times

**⚠ Changes something:** adds the phone to the test app's list, and a key to the phone's Secure Enclave.

The first two attempts are refused on purpose. After each, press **Back** on the phone to get the form again. For each, choose **Pair a phone** on the laptop. A code works once, for five minutes. It is a secret, so don't photograph it.

On the phone, choose **On my laptop**.

1. **Without the camera.** Choose **Scan the code** and refuse the camera. Then copy the code as text on the laptop, bring it over (Universal Clipboard works if both use the same Apple Account), and use **Pair with this code**. When the laptop asks, compare the digits and **press Return**.
   **Expect** "Flare Desk may not use the camera. Allow it in the Settings app, or paste the code." and later "Your laptop said no."
2. **With the camera.** **⚠ Changes something:** allow the camera for Flare Desk in the iPhone's Settings. iOS may restart the app. Choose **Scan the code**, try **Cancel** once, then scan. When the laptop asks, **press Esc**.
   **Expect** the camera picture behind the page, a page that looks normal after Cancel, and "Your laptop said no."
3. **For real.** Scan a new code, compare the digits, and choose **Allow**.
   **Expect** the same six digits on both, then "Connected to studio".

**Write down** what Return and Esc did, and whether scanning worked the first time and in dark mode. If the phone shows "Test app: this phone's key is in a plain file", or "This phone has no safe place for its key yet.", that is a bug: stop here and report it.

## D. Use it

Give the laptop a task that takes a while, such as "Write a long story about a lighthouse", and start another whenever it has finished.

1. **Watch.** Open the task on the phone. **Expect** the text to grow as on the laptop.
2. **Stop.** Press **Stop on studio**. **Expect** "Stopped" on both. This also shows that a request without a body gets through Serve.
3. **Send from the phone.** In the box "Ask studio…", write a short question and press the arrow. **Expect** the new task to open on the phone and its answer to appear on both. Wait until the answer is finished, because the box "Reply on studio…" appears only then. Ask something about the answer there. **Expect** an answer that fits the conversation, and that the keyboard never covers the box or the arrow.
4. **Send while the laptop is busy.** Start a long task on the laptop, then send a message from the phone's task list. **Expect** "studio is working on another task", and your text still in the box. When the task is done, send it again. **Expect** one task.
5. **Control Center.** During a task, open and close it. **Expect** that nothing is lost.
6. **Close the app.** Swipe it away in the app switcher and open it again. **Expect** "Connecting to studio…", then "Connected to studio", and no pairing form. This is the proof that the key was stored in the Secure Enclave.
7. **VoiceOver, if you use it or can turn it on.** **⚠ Changes something:** turn it on, and off afterwards. Send a message, open its task and stop it, by ear alone. **Write down** anything it doesn't say.
8. **Large text.** **⚠ Changes something:** in the iPhone's settings, choose **Accessibility → Display & Text Size → Larger Text**, turn on **Larger Accessibility Sizes** and move the slider to the end. **Expect** that the app's text grows at once, and that everything can still be read and reached in the chat, on the laptop's page and in Settings. Bars such as the one at the top grow less. With the phone on its side the text keeps its usual size. Set it back.
9. **Renew the key.** In the phone's task list, press **Renew this phone’s key**. **Expect** "This phone has a new key.", and that the list, a message and a stop still work. Close the app as in step 6 and open it again. **Expect** "Connected to studio", and no pairing form.
10. **The key while the phone is locked.** The phone needs a passcode. In a debug build, press **Debug: test the key while locked** at the bottom of the laptop's page. Lock the phone with the side button at once, wait 30 seconds, and unlock it. **Expect** "As it should be: iOS refused the key while the phone was locked, and it works again now", with the number of tries. Some seconds after locking, iOS still allows the key; those don't count. If the phone never counted as locked, it says "Not tested" after about two minutes: wait a little longer the next time. **Write down** the whole text. "Wrong" is a bug: report it. The test uses a key of its own and sends nothing. Then press **Debug: test an approval key** below it, which needs no laptop either. It makes a key, asks as for a note, signs once and deletes the key. Do it once with Face ID and once with the passcode: cover the camera until iOS offers it. **Expect** "As it should be: the key signed once, and it is deleted. The app stayed open the whole time." both times. **Write down** both texts. "The app counted as left" means that approving with the passcode would fail in step 12.
11. **Let the phone approve notes.** **⚠ Changes something:** adds a second key to the Secure Enclave. The phone needs a passcode, and Face ID or Touch ID. In the phone's task list, press **Set up approving**. iOS may ask once whether Flare Desk may use Face ID: allow it. **Expect** Face ID, then six digits. On the laptop, choose **Settings → Phones → Compare numbers…**. Press **Return** the first time. **Expect** that the phone says it wasn't allowed. Set it up again, compare the digits and choose **Allow**. **Expect** "This phone can approve new notes on studio" within a few seconds.
12. **Approve a note.** On the laptop, share an empty test folder, choose it for a new task and ask for a new note in it, such as "Write a note named lead.md that says Robin leads". Open the task on the phone, choose **Read the note**, read to its end and press **Approve**. **Expect** a dialog that names the file, the folder and the laptop. Choose **Cancel**. **Expect** no Face ID, and no file. Approve again and confirm, but cover the camera. **Expect** the passcode as another way, and with **Cancel** still no file. Then approve with Face ID. **Expect** the file on the laptop with exactly the text you read, and no second question. Ask for a second note under another name, and approve it with the **passcode** instead: cover the camera again and enter it. **Expect** the file, as before. If the phone says that it can't reach studio, the passcode screen counted as leaving the app: **write that down**. **Write down** everything iOS showed with Face ID, and with the passcode.
13. **Refuse, and stop approving.** Ask for another note and choose **Don’t create it** on the phone. **Expect** no Face ID and no file. Then choose **Stop approving** on the laptop and ask for one more. **Expect** that the phone shows the note without **Read the note**, and offers to set up approving.
14. **Ask about a folder.** In the phone's task list, look below the message box. **Expect** "This phone may not ask about any folder on studio yet", and where to allow one. **⚠ Changes something:** on the laptop, share a test folder in a conversation, with one made-up text file in it. Choose **Settings → Phones → Folders** at your phone, then **Allow…**, read the dialog and allow it. **Expect** the choice **Folder** on the phone within ten seconds. Choose the folder and ask something that only the file answers. **Expect** the right answer, the folder's name at the top, the file's name in the conversation, and **None** as the choice for the next message.
15. **Take the folder away.** Choose the folder on the phone again, but don't send yet. On the laptop, press **Stop** at the folder. Send. **Expect** "studio doesn’t let this phone ask about that folder now", and your text still in the box. Allow the folder again, ask for a long answer about the file, and press **Stop** at the folder while it is being written. **Expect** that the text and the file's name disappear from the phone, and "This answer was stopped, because the phone that asked may not use the folder any more." in their place.
16. **Texts, without the laptop.** Turn on airplane mode, switch to **On this phone** and press **+**. Copy a made-up letter of about two pages in Notes. Back in the app, choose **Highlight key points**, then **Paste**, and start. **Expect** "Reading part 1 of" and a number, then the whole letter with highlights, and **Next highlight** to go through them. Turn on VoiceOver and listen to one highlight. Press **Copy text** and paste it into Notes, then open **Share** and close it again. Start once more and press **Stop**, then **Retry**. Choose **Do something else → Draft a reply** and say in one line what you want to answer. **Expect** a draft that says that, and nothing sent. **Write down** the seconds until the first words and until the end, how warm the phone got, and anything the app got wrong. Turn airplane mode off.

## E. Break the connection

Keep a task running on the laptop, and open on the phone.

1. **Lock the phone** for five minutes, then unlock it. **Expect** the same task, and the text catches up.
2. **Wi-Fi to cellular and back.** **⚠ Changes something:** turn Wi-Fi off, wait, and turn it on again. **Expect** a short "Connection lost" at most, then the text goes on by itself. **Write down** how long it took.
3. **Tailscale off on the phone.** **⚠ Changes something:** turn it off and look, then go back to **Tasks on studio** and look again. Turn it on and press **Try again**. **Expect** "Connection lost" in the running task, "Can’t reach studio. Check that it is awake, Flare Desk is open, and Tailscale is on for both." in the list, then "Connected to studio".
4. **Laptop asleep.** Close the lid or choose **Sleep** for five minutes, then wake it. **Expect** the phone to connect again without pairing. **Write down** how long it took and whether you had to press **Try again**.

After each of these, check on the laptop that the task went on or finished there. Losing the phone must not stop it.

5. **Airplane mode right after sending.** **⚠ Changes something:** wait until the laptop is idle. Send a message from the phone and turn on airplane mode at once, then turn it off after a few seconds.
   There are three ways this can go:
   - **The network was gone before the message was sent.** "Can’t reach studio. …", and your text is still in the box. Nothing was sent. Try again, and be faster.
   - **It was sent, and the answer was lost.** "Checking whether studio got your message…". It can take half a minute to appear, and it is settled only after airplane mode is off again. If the message arrived, the note goes away and the task is at the top of the list. It doesn't open by itself.
   - **It was sent and didn't arrive.** The same check, then "studio didn’t get your message. Send it again?", once 75 seconds have passed since sending and the phone is connected. Send it again.

   **Write down** which one, and count the tasks with this message on the laptop: **never two**, also after sending it again. If you only saw the first, try once or twice more. Turn airplane mode off, and check that Wi-Fi and Tailscale are on.

6. **Not sending after all.** If the phone asks "Send it again?" in step 5, press **Don’t send** once. **Expect** the text back in the box it was written in. Don't press **Stop checking** in step 5: the message may still arrive after that, as the phone says.

7. **Airplane mode while renewing the key.** **⚠ Changes something:** press **Renew this phone’s key** and turn on airplane mode at once, then turn it off after a few seconds.
   **Expect** one of these: nothing was changed, and the phone can't reach the laptop; or "studio hasn’t confirmed this phone’s new key yet. …", which goes away by itself once the phone is connected in the task list; or "This phone has a new key.", if it was too fast. In each case the phone works afterwards and **never asks to pair again**.
   **Write down** which one. Check that Wi-Fi and Tailscale are on.

## F. End a pairing

**⚠ Changes something:** turns Tailscale off and on on the phone, and removes pairings from the test app. Nothing else is paired with it, so nothing of yours is lost.

### F1. Forget the laptop while it can't be told

1. Turn Tailscale off on the phone and choose **Forget this laptop…**, then **Forget studio**. It can take several seconds, because the phone tries to reach the laptop first.
   **Expect** "studio was forgotten here but still lists this phone. Remove it there too, in Settings → Phones."
2. Turn Tailscale on. On the laptop, remove the phone. It was the last one, so phone access turns off: turn it on again.
3. Pair again, as in C3.

### F2. Remove the phone while it is offline

1. Turn Tailscale off on the phone.
2. On the laptop, choose **Remove**. Phone access turns off with the last phone, so **turn it on again**. Otherwise the phone only learns that it can't reach the laptop.
3. Turn Tailscale on and press **Try again** on the phone.

**Expect** "This phone was removed from studio.", no tasks on the screen, and a form to pair again. The text may appear before you press **Try again**. **Forget this laptop…** is gone too, which is intended.

### F3. Reset the laptop

1. Pair again.
2. On the laptop: **Settings → Phones → Reset phone access → Reset…**. **Press Return**. **Expect** that nothing is removed.
3. Do it again and choose **Remove all and reset**, then turn phone access on again.

**Expect** the phone to say "This is not the laptop you paired with. Nothing was sent." Forget the laptop there. The phone shows the message from F1, but there is nothing left to remove on the laptop.

## G. Delete the app

**⚠ Changes something:** deletes Flare Desk on the phone with all its data. Skip this if you want to keep that data.

1. Pair once more, then delete the app on the phone. Install it again as in A4.
2. Open it and choose **On my laptop**.

**Expect** the pairing form. The laptop still lists the old entry: remove it there. **Write down** whether the phone is really unpaired.

## H. Undo everything

In this order. Leave out what you want to keep.

| Changed in | What                             | How to undo it                                                                                                                                                                      |
| ---------- | -------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| C2         | The published address            | `tailscale serve --https=7443 off`. Then run the two commands from A1 again: the output should match your record. Never use `tailscale serve reset`, which clears other entries too |
| C1         | The test app's data              | Quit it. Delete `~/Library/Application Support/com.flarellm.desk.test`. **Check the `.test` at the end:** without it, that is your real data                                        |
| C1         | The test app's key               | In Keychain Access, search the login keychain for `com.flarellm.desk.test.phone-access` and delete what is there                                                                    |
| A4, G      | The app and its key on the phone | Delete the app, or install the version you had. iOS may keep the key, which can't be used without the app and can't be seen or removed by hand                                      |
| D14        | The shared test folder           | Stop sharing it on the laptop, and delete it                                                                                                                                        |
| C3         | The camera permission            | **Settings → Flare Desk** on the phone. It goes with the app                                                                                                                        |
| A4         | Developer Mode                   | **Settings → Privacy & Security → Developer Mode** on the phone                                                                                                                     |
| A4         | The registered phone             | Your Apple developer account keeps it on its device list, where paid teams can disable it                                                                                           |
| A3         | The Rust version                 | `rustup override unset` in this folder, and `rustup target remove aarch64-apple-ios --toolchain 1.100.1` if you don't need it                                                       |
| B, D–F     | Text size, Wi-Fi, Tailscale      | On the phone: your text size, VoiceOver and airplane mode off, Wi-Fi and Tailscale on                                                                                               |
| A2         | HTTPS for the tailnet            | **Disable HTTPS** on the [DNS page](https://console.tailscale.com/admin/dns). It breaks HTTPS links to every machine on the tailnet, so skip it if you used it before               |
| A2         | The laptop's name                | Can be changed on the [Machines page](https://console.tailscale.com/admin/machines). With HTTPS on, going back to a personal name can publish that name                             |
| A2         | The name in the public log       | **Can't be undone**                                                                                                                                                                 |

## Results

Copy this, fill it in, and check it for names, addresses and logins before it goes anywhere public.

| Step                                | Result: as expected, or what happened |
| ----------------------------------- | ------------------------------------- |
| Date and commit                     |                                       |
| macOS, iOS, Xcode, Tailscale (both) |                                       |
| iPhone model                        |                                       |
| A4 Build and install                |                                       |
| B1 `Available within your tailnet`  |                                       |
| B2 Wi-Fi, the Events block          |                                       |
| B2 Cellular, the Events block       |                                       |
| B2 Login present                    |                                       |
| B3 Without Serve, with Serve        |                                       |
| B4 Forged login                     |                                       |
| B5 Not reachable after the probe    |                                       |
| C1 Empty conversation list          |                                       |
| C2 A browser learns nothing         |                                       |
| C2 Local network prompt, either     |                                       |
| C3 Camera refused, code pasted      |                                       |
| C3 Return refuses, Esc refuses      |                                       |
| C3 Camera scan, light and dark      |                                       |
| C3 Same digits, paired              |                                       |
| D1 Text grows live                  |                                       |
| D2 Stop                             |                                       |
| D3 Sent, answered, replied          |                                       |
| D3 Keyboard and message box         |                                       |
| D4 Refused while busy, sent later   |                                       |
| D5 Control Center                   |                                       |
| D6 Still paired after closing       |                                       |
| D7 VoiceOver                        |                                       |
| D8 Largest text                     |                                       |
| D9 New key                          |                                       |
| D10 Key refused while locked        |                                       |
| D10 Approval key, Face ID           |                                       |
| D10 Approval key, passcode          |                                       |
| D11 Approving refused, then allowed |                                       |
| D12 Approved, with what iOS showed  |                                       |
| D12 Approved with the passcode      |                                       |
| D13 Refused, and approving stopped  |                                       |
| D14 Asked about a folder            |                                       |
| D15 Folder taken away               |                                       |
| D16 Texts, seconds and mistakes     |                                       |
| E1 Locked for five minutes          |                                       |
| E2 Wi-Fi and cellular, seconds      |                                       |
| E3 Tailscale off and on             |                                       |
| E4 Laptop asleep, seconds           |                                       |
| E5 Airplane mode, never two tasks   |                                       |
| E6 Not sent, text back              |                                       |
| E7 New key, connection lost         |                                       |
| E Tasks went on without the phone   |                                       |
| F1 Forgotten while offline          |                                       |
| F2 Removed while offline            |                                       |
| F3 Return keeps the phones          |                                       |
| F3 Phone refuses the new key        |                                       |
| G Unpaired after reinstalling       |                                       |
| H Same Serve status as before       |                                       |

## Not in this sitting

These need code that isn't finished, or a second iPhone. They stay open on the [task list](device-pairing.md#tasks).

- **Leftover keys.** If iOS keeps the key when the app is deleted, the next start removes it. No screen shows this, so it needs a small test in debug builds that lists the keys.
- **The key doesn't survive a restore to another phone.** This needs a second iPhone that can be erased.
- **The approval key without a passcode.** Turning the passcode off should delete the key, and the phone should then say that it is gone. Turning it off also removes the cards from Apple Pay, so try this only on a phone without any.
