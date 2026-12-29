# Getting text into the phone app

The iPhone and iPad app can read text from paper or from photos, and take text that you share from another app. It works on the device with Apple's own frameworks: no network request of its own, no third-party code.

## What it does

Both buttons are on the screen for a text: on the phone's empty chat, choose **Highlight key points**, **Explain simply** or **Draft a reply**. An iPad has that screen only in a narrow window, as wide as a phone.

- **Scan** opens the system's document camera. You can scan several pages.
- **From a photo** opens the system's photo picker, for up to 10 photos. The picker runs outside the app, which gets only the photos you choose, so it never asks for access to your photo library. If a photo is only in iCloud, iOS downloads it.

Both give the page plain text and nothing else. The pictures stay in the native part of the app, which lets go of each one after reading it. Nothing is stored or given to a model until you ask something about the text.

| What happens                        | What you get                                                                                             |
| ----------------------------------- | -------------------------------------------------------------------------------------------------------- |
| Several pages or photos             | One text, in your order, with an empty line between them                                                 |
| You cancel                          | Nothing changes                                                                                          |
| No text in the picture              | A message that says so                                                                                   |
| You refused the camera              | A message that says where to allow it, and that you can choose a photo                                   |
| No camera, as in the Simulator      | A message that says to choose a photo                                                                    |
| More than 12,000 characters         | The first 12,000, and a line that says so. It is the most that the screen takes. Later pages aren't read |
| Some pages or photos have no text   | The text of the others, and a line that says how many had none                                           |
| You already typed or pasted a text  | A question: add the new text below, replace yours, or don't use it                                       |
| You close the screen meanwhile      | The text is there when you open it again, unless the app was closed                                      |
| One of several photos can't be read | A message, and no text, so that a missing page isn't overlooked. A photo has a minute to load            |

## Share to Flare

**Only Simulator builds have this so far.** On a device it needs [two things from Apple](#what-a-device-needs).

Choose **Flare Desk** in another app's share menu. A small sheet takes the text out and says that it is waiting in Flare Desk. iOS doesn't let the sheet open the app, so you open it yourself. Flare Desk then shows the text and asks what to do with it. This works on a full-screen iPad too.

| What you share                                | What Flare gets                                                                         |
| --------------------------------------------- | --------------------------------------------------------------------------------------- |
| Selected text                                 | That text                                                                               |
| A page in Safari                              | The text that the open page shows, or the part you selected                             |
| A link from another app                       | The words that the app sends with it. If there are none, a message that says what to do |
| A text file                                   | Its text                                                                                |
| A PDF of up to 20 MB with a text layer        | Its text                                                                                |
| A PDF with some scanned pages                 | The text of the other pages. The sheet says how many had none                           |
| A text file in an older encoding              | A message to select and share the text instead. Flare reads UTF-8 and UTF-16            |
| Several texts or files at once                | A message to share them one by one                                                      |
| A text with something else, such as a picture | The text. The sheet says that the rest was left out                                     |
| A scanned PDF, or one with a password         | A message that says why not                                                             |
| Anything else                                 | Flare Desk isn't offered, or says that it can't take it                                 |

- **Flare never opens a shared link.** Safari hands over the text of the page that is already open.
- The sheet copies text only, never the file. It ignores the file's name and where it came from.
- The text waits in a folder that only Flare Desk and its sheet can reach. It isn't in backups, and iOS encrypts it while the phone is locked. The app deletes a text only once you have sent it to a model or chosen **Don't use it**, or replaced it with another text. If the app stops before that, the text comes again. At most 10 wait; the sheet refuses more until you have used some.
- Texts come one at a time, the oldest first, when the app starts and when you come back to it. If you already have a text there, Flare asks whether to add the new one below, replace yours, or not use it.
- You can close the screen, or empty the field, and lose nothing: the shared text comes back the next time you return to the app, and not before. After you send one, the next also waits until then or until you open the screen, so that it doesn't cover the answer.
- Nothing runs by itself. A model sees the text only when you choose what to do with it.
- The limit of 12,000 characters applies here too.

### What a device needs

A share extension is a second small app inside the first. Before a device build can have it, the Apple developer account needs:

1. an **app group**: `group.com.flarellm.desk`;
2. a second **app ID**: `com.flarellm.desk.share`, with the App Groups capability and that group;
3. the App Groups capability with the same group on the app's own ID, `com.flarellm.desk`;
4. new **provisioning profiles** for both IDs.

Then set `FLARE_SHARE_desk` to `"YES"` in `src-tauri/gen/apple/project.yml` and run `xcodegen generate` in that folder. Until then, device builds leave the extension out and are signed exactly as before.

**Flare Test** is the same app under its own name, so that it can be installed beside Flare Desk without touching its data. It needs the same four things, with `com.flarellm.desk.test`, `com.flarellm.desk.test.share` and `group.com.flarellm.desk.test`. `scripts/flare-test-ios.sh` builds it, always with the share extension, and takes the options of `tauri ios build`:

```sh
scripts/flare-test-ios.sh --debug --target aarch64-sim
```

Two things to know before a build for a device, with either app:

- **Xcode may change the Apple account.** `tauri ios build` always passes `-allowProvisioningUpdates` to Xcode, which then registers missing IDs and makes profiles by itself, if it is signed in.
- To prevent that, run `xcodebuild` without that option. It takes the choice as `FLARE_BUILD=test`, but the app's own ID is then still Flare Desk's in the project, and such a build **would replace Flare Desk on the phone**. Change `PRODUCT_BUNDLE_IDENTIFIER` of the app's target first.

## Limits

- **Reading makes mistakes**, above all with handwriting, small print and tables. Check the text before you use it.
- From iOS 16 on, the language is recognized. On iOS 15, only the languages the phone is set to are read.
- Items beside each other, such as a product and its price, stay on one line. Columns are read in the order that Apple's framework finds them.

## Text from outside is untrusted

Paper, photos and shared text can contain instructions written for a model. So the host removes characters that show nothing or turn text around, and text from outside may go to a model only in a step that has no tools.

## How it is built

- `plugins/tauri-plugin-capture` is the Swift part (VisionKit, Vision, PhotosUI). The page has no permission to call it.
- `src-tauri/src/capture.rs` calls it, tidies the text and cuts it.
- `src-tauri/gen/apple/ShareToFlare` is the share extension. It has no model and no Rust code. `src-tauri/src/shared.rs` takes what it leaves.
- `src/host/capture.ts` is what the page uses. `capture` is null on every other platform.

## What was tested

Automated tests cover the order of lines, rows and columns, the limits, invisible characters, what the page gets, and the buttons with a simulated host.

In the iOS 27.0 Simulator, with made-up pictures (28 December 2026):

- A letter and a receipt together came back complete and in the order they were chosen, with each price beside its product.
- Six pages of small print and a receipt were cut at the limit, then 20,000 characters, and marked as cut. The text had a few wrong words.
- A letter together with a picture without text gave the letter, and said that one had none.
- A picture without text, swiping the picker away and refusing the camera each gave the result in the table above.
- No picture was in the app's folder afterwards.
- With the buttons on the text screen: a letter with a picture without text, four pages of small print cut at 12,000 characters, adding below and replacing, cancelling with a text on the screen, and Scan without a camera. This was in light and dark and with the largest text size, though not every case in each.

Sharing, in the same Simulator with made-up pages and files:

- A page in Safari gave the text that it shows, without a hidden paragraph. A word selected on that page gave only that word. A two-page PDF and a text file gave all their text.
- A PDF with only a drawing gave the message that says why not. One with a drawing between two pages of text gave the text, and the sheet said that one page has none.
- Two files at once were refused with the message above.
- The app gave the waiting texts in the order they were shared. Each one came again until the page said that it had it, also after the app was stopped. Afterwards the folder was empty.
- A page shared from Safari opened the text screen when the app started, and again after the screen was closed and the app was stopped. Sending it stored it in a conversation and emptied the folder.
- With another text on the screen, two more shared pages came one after the other on returning to the app. One was not used and one replaced the text. After another restart nothing came again.
- No model was set up for this, so no model has answered a shared text yet.

Flare Test and Flare Desk, installed side by side, were both in the share menu under their own names. A page shared with Flare Test reached only that app. The words in the sheet say Flare Desk in both.

A device build with a test signature, which needs no Apple account, has no extension and no entitlements, as before.

`scripts/test-share.sh` runs the extension's own code on a Mac, without its sheet and without the system's share menu.

**Not tested:**

- **Scanning with a real camera.** The Simulator has none, so nobody has scanned a page with this app yet, neither one nor several.
- A real iPhone or iPad: how long reading takes, and how much memory it needs with large photos.
- Sharing on a real device. That needs the entries in the Apple account, and nobody has made a signed build with the extension, of either app.
- In the share menu itself: text selected in apps other than Safari, a link from another app, cancelling the sheet, and whether Flare Desk stays out of the menu for pictures.
- iOS 15 to 26, languages other than English, handwriting, and photos that are only in iCloud.
