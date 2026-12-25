# Phone control (Android)

Flare Desk can act on an Android phone through an accessibility service that
ships inside the app. This document covers the permission model, what the
service can and cannot see, the approval rules that apply once the tools join
the model loop, and what stays out of scope.

Status: the actuator exists as a Tauri 2 mobile plugin
(`plugins/tauri-plugin-phone`), with a Rust API the host can call, a fake for
tests, and a hidden developer screen in Settings that proves the pipeline on an
emulator. The model cannot reach it yet; `src-tauri/src/phone_tools.rs` holds
the tool registry, parser and session (approval rule and executor) the host
will use. Release builds have none of the Android side: the service, its
manifest entry and the Kotlin plugin are in `android/src/debug`, and the Rust
plugin reports `Unsupported`, as it does on desktop. Android does not list
Flare Desk under Settings > Accessibility there. Connecting the model means
moving that folder back to `src/main` and the `cfg` in `src/lib.rs` with it.

## How it is built

| Layer             | Where                                                                 | Role                                                                                                                                                                                                         |
| ----------------- | --------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Kotlin service    | `plugins/tauri-plugin-phone/android/.../PhoneAccessibilityService.kt` | An `AccessibilityService` the system binds after the user turns it on. Reads the window in front, dispatches gestures, sets text, presses back/home/recents, launches apps, takes screenshots (Android 11+). |
| Kotlin plugin     | `.../PhonePlugin.kt`                                                  | The Tauri bridge. One `@Command` per operation, run on one worker thread; refuses every action while the service is off.                                                                                     |
| Rust plugin crate | `plugins/tauri-plugin-phone/src/`                                     | `PhoneActuator` trait, typed models, argument validation, `FakePhone` for tests, an Android backend over `run_mobile_plugin`, and an `Unsupported` backend for desktop and iOS so the app builds everywhere. |
| Webview commands  | `plugins/tauri-plugin-phone/src/commands.rs` + `permissions/`         | `invoke("plugin:phone\|tree")` and friends, enabled by `phone:default` in the Android debug-only `phone-dev` capability. Used only by the developer screen.                                                  |
| Host-side tools   | `src-tauri/src/phone_tools.rs`                                        | `ToolSpec`s with read/write scope, `parse` from a model call, and `PhoneSession` with `check` and `execute` over any `PhoneActuator`. Not wired into `host.rs` yet.                                          |
| Developer screen  | `src/PhoneDev.tsx`, `src/phone-control.ts`                            | Settings → _Phone control (developer preview)_, Android debug builds only (`TAURI_ENV_DEBUG`).                                                                                                               |

The trait the host sees:

```rust
pub trait PhoneActuator: Send + Sync {
    fn status(&self) -> Result<Status>;
    fn request_permission(&self) -> Result<()>;          // opens the system page
    fn tree(&self, options: &TreeOptions) -> Result<Tree>;
    fn screenshot(&self, options: &ScreenshotOptions) -> Result<Screenshot>;
    fn tap(&self, tap: &Tap) -> Result<ActionResult>;
    fn type_text(&self, input: &TypeText) -> Result<ActionResult>;
    fn swipe(&self, swipe: &Swipe) -> Result<ActionResult>;
    fn press(&self, press: &Press) -> Result<ActionResult>; // back | home | recents
    fn launch(&self, package: &str) -> Result<ActionResult>;
}
```

Every argument is range-checked in Rust before it reaches Kotlin (`validate.rs`):
tree depth ≤ 64 and ≤ 2000 nodes, text ≤ 2000 characters with no control
characters besides newline and tab, coordinates on screen, swipes 50–5000 ms
that are at least 120 px long and 200 px per second (shorter or slower ones act
as a tap or a long press), package names that are dot-separated identifiers,
screenshots 64–2048 px.

### Acting on what was read

Every tap, text entry, swipe and `back` names the `generation` of the screen
read it was decided from. The service carries it out only if all of this holds:

- That read is the latest, and no action was done since. An action uses the
  read up, whether or not it succeeds.
- The window in front is the same window of the same app.
- A second look, past Android's node cache, finds the target as it was read:
  class, id, labels, bounds and states. For a click this covers the element
  that takes the press and everything inside it, for a point everything under
  it, including all of each clickable element there. A list row that was
  recycled for another item fails here.
- For a point, and for the start of a swipe, no other window covers it (the
  keyboard, the notification shade, a system bar).

Otherwise it fails with a message that says to read the screen again.

### Threads and time limits

Tauri calls Android plugins on the UI thread. The plugin moves reads, image
work and actions to one worker thread. The Rust side stops waiting 10 seconds
after a call (plus a swipe's own length). The service refuses a call it has not
started within 5 seconds, so an action the host gave up on does not happen
later. A call that times out while under way may still have acted, which the
error says.

## Permission model

Android has no runtime permission for accessibility services. The user turns
the service on by hand under **Settings → Accessibility → Flare Desk**, reads
the description Android shows there (`strings.xml`), and can turn it off at any
time from the same page. `request_permission` only opens that page. The app
can tell whether the service is bound (`status().serviceEnabled`) but cannot
grant, keep, or re-enable it.

Three further gates sit on top of that system switch:

1. **The plugin acts only when asked.** The service handles no events on its
   own beyond remembering the foreground package; every read or action is a
   call the Rust host (or, today, the developer screen) makes while the app is
   running.
2. **A phone session the user starts.** When the tools are wired in, the host
   will enable them for one task the way folder tools are enabled by a folder
   grant: the user picks the app the task is for, and the task gets a
   `PhoneSession::new(package)` and the `Budget::with_tools()` ceilings
   (8 model steps, 12 tool calls, one timeout per action).
3. **Approvals bound to the exact action**, reusing the `Approval` record from
   the folder tools (tool, arguments, device, and the screen read the action
   targets, hashed into `binding`). Approving one action never approves another.

## What the service can and cannot see

Can see, within the window in front:

- Each visible view's class, text, content description, hint, resource id, screen
  bounds, and its clickable / editable / focused / scrollable / checkable /
  checked / selected / enabled states, flattened in document order with depth
  and parent ids. Web content inside a WebView appears as nodes too.
- The package of the window in front.
- A JPEG screenshot of the display (Android 11+), scaled to at most 2048 px
  on its longer side, 720 by default.

Cannot see or does not report:

- **Password fields.** They are listed with `password: true` and without text,
  description or hint, and so is everything inside them. A field counts as one
  when Android flags it, when its input type is a password (which stays so
  while "show password" is on), or when it is editable and its id or label
  names a secret (`password`, `pin`, `cvv`, …). See the limits below.
- Anything in a window that is not in front (other apps, the status bar's
  contents, notifications), the clipboard, keystrokes, or events over time.
  The service subscribes to window-state changes only, and uses them for the
  foreground package.
- Views the app marks as not important for accessibility, and content the
  system hides from accessibility services (secure windows such as banking
  apps with `FLAG_SECURE` appear blank in screenshots).
- Hidden nodes, unless the caller sets `visibleOnly: false`.

Nothing the service reads leaves the device: results go to the Rust host in
the same process, and the model runs on the device.

## Approval rules once the tools are wired in

`phone_tools::PhoneSession` holds the session's app and its last read. `check`
encodes the rules below, and `execute` refuses an action whose reason the user
did not approve; the tests in `phone_tools_tests.rs` pin them. The rules fail
closed: what cannot be checked asks.

| Operation          | Tool                         | Runs at once when                                                                                                                              | Otherwise                |
| ------------------ | ---------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------ |
| Read the node tree | `phone_read_screen`          | Always; if another app is in front, only its package name is returned                                                                          |                          |
| Screenshot         | `phone_screenshot`           | Always; the image goes to the UI, the model gets its size                                                                                      |                          |
| Tap, long press    | `phone_tap`                  | Every element that could take the press has a label in plain English letters, shown in full, and no label or id inside it has a sensitive word | Asks, naming the element |
| Type               | `phone_type`                 | The field has a hint or description that passes the same check, and is not a password field                                                    | Asks, naming the field   |
| Swipe              | `phone_swipe`                | It goes up or down, starts on something scrollable, not on a sensitive element, and not within 5% of the top or bottom                         | Asks                     |
| Back               | `phone_press(back)`          | The session's app was just read                                                                                                                | Refused until it is read |
| Home or recents    | `phone_press(home\|recents)` | Never                                                                                                                                          | Asks (leaves the app)    |
| Open an app        | `phone_launch`               | It is the session's own app                                                                                                                    | Asks, naming the package |

Taps, typing, swipes and back are refused, not asked about, without a current
read of the session's app. A tap or swipe on a screen that was only read in
part (over 300 nodes by default, or more than 4 seconds of reading, or
an element that Android did not return) always asks.

How a tap is resolved: a node stands for the nearest clickable element at or
above it, which is what the service presses. A point stands for every clickable
element under it, since the read does not tell which one is on top. Labels are
the text, description and hint of that element and everything inside it. Labels
match whole words (`Sender` does not match `send`); ids also match parts of
words (`btnsend`, `sendButton`). The words cover sending, paying, deleting and
confirming in English and, unaccented, a number of other languages. A label
with accented letters or in another script always asks.

### Remaining limits

- **Labels are the app's word.** An app can label a button "Next" and send a
  payment. A sensitive word missing from the list, in English or in another
  language written in plain ASCII, runs at once.
- **Apps that draw their own controls** (games, canvases) may report nothing,
  and then a tap asks. They may also report one large element with a harmless
  label, and then it does not.
- **Non-English apps ask for almost every tap.** That is the safe side, not a
  usable one; proper language support is still to be done.
- **A revealed password can still be read** where the app switches the field to
  plain text and neither its input type, id nor label says what it is. This is
  most likely in web pages, or where the app shows the password outside a field.
- **Secure windows are not detected.** Android does not tell an accessibility
  service that a window has `FLAG_SECURE`. Its screenshot is blank, but its
  text is read like any other.
- **Screenshots are not redacted.** They go to the UI only, never to the model.
- **A small gap remains** between the second look and the action. The screen
  can change in those milliseconds.
- **Screens that keep changing** (a clock or progress bar inside the target)
  can refuse an action again and again.
- **Before Android 13** the service asks for every node again instead of
  dropping the cache, which is slower. That path has not been run on a device.
- **The approval card needs a place to appear.** Approving inside Flare Desk
  brings Flare Desk to the front and makes the read stale. The wiring has to
  return to the session's app, read again and confirm that the approved element
  is still the same, or ask in an overlay.

Reads are free within a session, but still bounded (300 nodes, 120 characters
of text each by default) so one screen cannot flood the context of a small
model. Results are rendered through the same `tools::render` as file tools,
which clips them at 16 KB.

## Wiring plan (next task)

1. Add `PhoneSession` to `Task` next to `grant_id`, started from the composer
   by picking an app; `Budget::with_tools()` applies.
2. In `Host::handle_call`, dispatch `phone_*` names to `phone_tools::parse` →
   `PhoneSession::check` → either `execute` on `app.phone()` in a blocking task,
   or an `Approval` checkpoint (`WaitingForApproval`) the user decides in the
   UI. `execute` takes the approved reason. The host's tool timeout must be
   longer than the plugin's own (10 seconds, up to 15 for a swipe). Solve the
   approval card limit above first.
3. Show each action in the chat's tool activity as it happens, with the
   screenshot when one is taken.
4. Tighten the capability: the webview can call the plugin only in Android
   debug builds today (`src-tauri/capabilities/debug/phone-dev.json`, which
   `build.rs` leaves out of release builds). Once the host owns the tools,
   drop the write commands from it, keeping `status`, `request_permission`
   and the reads for the developer screen.
5. Validate on a device with a real model; the phone's own keyboard and the
   model's prompt both compete for the small context.

## Out of scope

- **ADB, shell, root.** The plugin never runs commands, never touches ADB, and
  ships no shell. There is no way to add one from the model side: the only
  operations are the nine in the trait.
- **Background execution.** The service does no work while the app is not
  running a task; Flare Desk already interrupts tasks when it leaves the
  foreground (`on_window_event`), and a phone session ends the same way. A
  foreground service for long tasks is a separate decision.
- **Arbitrary intents and system settings.** `launch` resolves a package's
  launcher activity only (declared with a `<queries>` filter); no URIs, extras,
  or settings pages other than the accessibility page.
- **Hardware keys and the lock screen.** No power, volume, fingerprint, or
  unlock; `press` offers back, home and recents.
- **Reading other apps' data at rest.** The service sees only what is on
  screen in the window in front.
- **iOS.** Apple offers no equivalent API to third-party apps; the plugin
  reports `Unsupported` there.

## Developer screen and emulator demo

Settings → _Phone control (developer preview)_ (Android, debug builds only) has:

- **Open accessibility settings** / **Refresh status**: the permission flow.
  The status line also refreshes when the app comes back to the foreground.
- **Read this screen**: dumps the node tree of the window in front (this app)
  and lists it as `#id class “text” [flags] @bounds`.
- **Run tap demo**: reads the tree, finds the _Tap target_ button by its text,
  and taps it by node id through the service; its counter increments.
- **Run type demo**: reads the tree, finds the editable node whose bounds
  contain the _Type target_ field, and sets its text through the service.
- **Screenshot**, **Open app** (package name), **Swipe up**, **Back**,
  **Home**: one button per operation.

Verified on 2026-12-22 on a Pixel 7 / Android 15 (API 35) emulator with the
Qwen3 0.6B Q8_0 model downloaded in-app and answering a chat message:

| Step                     | Result                                                                                                                                                                                               |
| ------------------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `status` before enabling | `Service off · Android API 35 · screenshots yes`                                                                                                                                                     |
| `request_permission`     | Opened the system Accessibility page with _Flare Desk_ under _Downloaded apps_, showing the description from `strings.xml`; the system asked _Allow Flare Desk to have full control of your device?_ |
| `status` after enabling  | `Service on … front: com.flarellm.desk`                                                                                                                                                              |
| `tree`                   | `com.flarellm.desk · 44 nodes`, WebView content included (`#5 Button “Open guided setup” [clickable] @49,70-…`)                                                                                      |
| `tap` by node id         | `tapped #30 Button via click action`; the counter went from 0 to 1                                                                                                                                   |
| `screenshot`             | `216×480 image/jpeg, 15 KB`, shown in the panel                                                                                                                                                      |
| `type_text` by node id   | The field read `hello from the service`                                                                                                                                                              |
| `launch`                 | `com.android.settings` came to the front                                                                                                                                                             |

The safety checks were run on 2026-12-25 on the same emulator, through the
plugin's own commands, against a throwaway test app:

| Case                                                                  | Result                                                                                         |
| --------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------- |
| Password field, revealed password field, "visible password" field     | No text, description or hint reported                                                          |
| Tap by node, by a child of a clickable box, by point                  | The right element was pressed                                                                  |
| Second tap from the same read; older generation                       | Refused: out of date                                                                           |
| A row rebound to another label after the read, by node and by point   | Refused: that part changed                                                                     |
| A reused row, touched at its blank side away from the label           | Refused: that part changed                                                                     |
| A dialog, another app or the notification shade opened after the read | Refused: another window                                                                        |
| Point under the keyboard or the status bar                            | Refused: something covers it                                                                   |
| One-pixel swipe, 200 px in 5 s                                        | Refused: acts as a tap or a long press                                                         |
| Reading a list of 1,500 rows                                          | Stopped at 4 s, marked truncated; `status` on the UI thread answered in under 120 ms meanwhile |
| Test app frozen                                                       | Read failed after 5 s; a tap queued behind it was refused as too late                          |
| `FLAG_SECURE` window                                                  | Screenshot blank, text still read (see the limits)                                             |

Right after the app starts, the first read of its own WebView can return only
the outer nodes, because the WebView builds its tree on demand. Read again.

![Developer screen after the demo](screenshots/phone-control-demo.png)

To run it: install the Android SDK, NDK and a JDK 17 as in
`docs/mobile-feasibility.md` §8, start an emulator, then

```sh
npm run tauri android build -- --debug --target aarch64 --apk
(cd src-tauri/gen/android && ./gradlew :tauri-plugin-phone:testDebugUnitTest) # after a build
adb install -r src-tauri/gen/android/app/build/outputs/apk/universal/debug/app-universal-debug.apk
```

or `npm run tauri android dev` against the running emulator.
