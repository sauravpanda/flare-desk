# Getting text into the phone app

The iPhone and iPad app can read text from paper or from photos. It works on the device with Apple's own frameworks: no network request of its own, no third-party code.

## What it does

Both buttons are on the screen for a text: on the phone's empty chat, choose **Summarise**, **Explain simply** or **Draft a reply**. An iPad has that screen only in a narrow window, as wide as a phone.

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

## Limits

- **Reading makes mistakes**, above all with handwriting, small print and tables. Check the text before you use it.
- From iOS 16 on, the language is recognized. On iOS 15, only the languages the phone is set to are read.
- Items beside each other, such as a product and its price, stay on one line. Columns are read in the order that Apple's framework finds them.

## Text from outside is untrusted

Paper and photos can contain instructions written for a model. So the host removes characters that show nothing or turn text around, and text from outside may go to a model only in a step that has no tools.

## How it is built

- `plugins/tauri-plugin-capture` is the Swift part (VisionKit, Vision, PhotosUI). The page has no permission to call it.
- `src-tauri/src/capture.rs` calls it, tidies the text and cuts it.
- `src/host/capture.ts` is what the page uses. `capture` is null on every other platform.

## What was tested

Automated tests cover the order of lines, rows and columns, the limits, invisible characters, what the page gets, and the buttons with a simulated host.

In the iOS 27.0 Simulator, with made-up pictures (28 December 2026):

- A letter and a receipt together came back complete and in the order they were chosen, with each price beside its product.
- Six pages of small print and a receipt were cut at the limit, then 20,000 characters, and marked as cut. The text had a few wrong words.
- A picture without text, swiping the picker away and refusing the camera each gave the result in the table above.
- No picture was in the app's folder afterwards.
- With the buttons on the text screen: a letter with a picture without text, four pages of small print cut at 12,000 characters, adding below and replacing, cancelling with a text on the screen, and Scan without a camera. This was in light and dark and with the largest text size, though not every case in each.

**Not tested:**

- **Scanning with a real camera.** The Simulator has none, so nobody has scanned a page with this app yet, neither one nor several.
- A real iPhone or iPad: how long reading takes, and how much memory it needs with large photos.
- iOS 15 to 26, languages other than English, handwriting, and photos that are only in iCloud.
