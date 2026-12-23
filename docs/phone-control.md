# Phone control (Android)

Flare Desk can act on an Android phone through an accessibility service that
ships inside the app. This document covers the permission model, what the
service can and cannot see, the approval rules that apply once the tools join
the model loop, and what stays out of scope.

Status: the actuator exists as a Tauri 2 mobile plugin
(`plugins/tauri-plugin-phone`), with a Rust API the host can call, a fake for
tests, and a hidden developer screen in Settings that proves the pipeline on an
emulator. The model cannot reach it yet; `src-tauri/src/phone_tools.rs` holds
the tool registry, parser, approval rule and executor the host will use.

## How it is built

| Layer             | Where                                                                 | Role                                                                                                                                                                                                         |
| ----------------- | --------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Kotlin service    | `plugins/tauri-plugin-phone/android/.../PhoneAccessibilityService.kt` | An `AccessibilityService` the system binds after the user turns it on. Reads the window in front, dispatches gestures, sets text, presses back/home/recents, launches apps, takes screenshots (Android 11+). |
| Kotlin plugin     | `.../PhonePlugin.kt`                                                  | The Tauri bridge. One `@Command` per operation; refuses every action while the service is off.                                                                                                               |
| Rust plugin crate | `plugins/tauri-plugin-phone/src/`                                     | `PhoneActuator` trait, typed models, argument validation, `FakePhone` for tests, an Android backend over `run_mobile_plugin`, and an `Unsupported` backend for desktop and iOS so the app builds everywhere. |
| Webview commands  | `plugins/tauri-plugin-phone/src/commands.rs` + `permissions/`         | `invoke("plugin:phone\|tree")` and friends, enabled by `phone:default` in the Android debug-only `phone-dev` capability. Used only by the developer screen.                                                  |
| Host-side tools   | `src-tauri/src/phone_tools.rs`                                        | `ToolSpec`s with read/write scope, `parse` from a model call, `approval_reason`, `execute` over any `PhoneActuator`. Not wired into `host.rs` yet.                                                           |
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
    fn press(&self, key: Key) -> Result<ActionResult>;   // back | home | recents
    fn launch(&self, package: &str) -> Result<ActionResult>;
}
```

Every argument is range-checked in Rust before it reaches Kotlin (`validate.rs`):
tree depth ≤ 64 and ≤ 2000 nodes, text ≤ 2000 characters with no control
characters besides newline and tab, coordinates on screen, swipes 50–5000 ms,
package names that are dot-separated identifiers, screenshots 64–2048 px. Node
ids come from one screen read (its `generation`); a tap that names an older
generation fails instead of hitting whatever moved into that slot.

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
   `PhoneSession { package }` and the `Budget::with_tools()` ceilings
   (8 model steps, 12 tool calls, one timeout per action).
3. **Approvals bound to the exact action**, reusing the `Approval` record from
   the folder tools (tool, arguments, device, and the screen read the action
   targets, hashed into `binding`). Approving one action never approves another.

## What the service can and cannot see

Can see, within the window in front:

- Each visible view's class, text, content description, resource id, screen
  bounds, and its clickable / editable / focused / scrollable / checkable /
  checked / selected / enabled states, flattened in document order with depth
  and parent ids. Web content inside a WebView appears as nodes too.
- The package of the window in front.
- A JPEG screenshot of the display (Android 11+), scaled to at most 2048 px
  on its longer side, 720 by default.

Cannot see or does not report:

- **Password fields.** Nodes flagged `isPassword` are listed with `text: null`
  and `password: true`. This follows the flag, not the secret: a field whose
  "show password" toggle is on reports `isPassword: false`, and its text is
  read like any other, and `contentDescription` is reported either way.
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

`phone_tools::PhoneAction::approval_reason` encodes the agreed rules; the
tests in `phone_tools_tests.rs` pin them.

| Operation                                                               | Tool                                                          | Scope | When it runs                                                                                         |
| ----------------------------------------------------------------------- | ------------------------------------------------------------- | ----- | ---------------------------------------------------------------------------------------------------- |
| Read the node tree                                                      | `phone_read_screen`                                           | read  | At once, within the session                                                                          |
| Screenshot                                                              | `phone_screenshot`                                            | read  | At once; the image goes to the UI, the model gets its size                                           |
| Tap, type, swipe, back                                                  | `phone_tap`, `phone_type`, `phone_swipe`, `phone_press(back)` | write | At once, visibly, while the user watches; the session's Stop cancels the task before the next action |
| Tap something that looks like it sends, pays, orders, deletes or shares | `phone_tap` on a node whose label contains one of those words | write | Waits for approval, naming the element                                                               |
| Home or recents                                                         | `phone_press(home\|recents)`                                  | write | Waits for approval (leaves the app)                                                                  |
| Open another app                                                        | `phone_launch` to a package other than the session's          | write | Waits for approval, naming the package                                                               |

The sensitive-label check is a word match on the node's text, description and
resource id (`send`, `pay`, `buy`, `purchase`, `checkout`, `order`,
`confirm`, `submit`, `post`, `share`, `call`, `transfer`, `delete`); `Sender`
does not match `send`. It is a floor, not a guarantee: an app can label a
Send button with an icon only. The approval UI will show the element's bounds
on the latest screenshot so the user sees what will be tapped.

Reads are free within a session, but still bounded (300 nodes, 120 characters
of text each by default) so one screen cannot flood the context of a small
model. Results are rendered through the same `tools::render` as file tools,
which clips them at 16 KB.

## Wiring plan (next task)

1. Add `PhoneSession` to `Task` next to `grant_id`, started from the composer
   by picking an app; `Budget::with_tools()` applies.
2. In `Host::handle_call`, dispatch `phone_*` names to `phone_tools::parse` →
   `approval_reason` → either `execute` on `app.phone()` inside the existing
   tool timeout, or an `Approval` checkpoint (`WaitingForApproval`) the user
   decides in the UI.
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

![Developer screen after the demo](screenshots/phone-control-demo.png)

To run it: install the Android SDK, NDK and a JDK 17 as in
`docs/mobile-feasibility.md` §8, start an emulator, then

```sh
npm run tauri android build -- --debug --target aarch64 --apk
adb install -r src-tauri/gen/android/app/build/outputs/apk/universal/debug/app-universal-debug.apk
```

or `npm run tauri android dev` against the running emulator.
