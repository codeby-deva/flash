# Flash in Rust (Tauri)

This folder is the Rust build of Flash. It replaces Electron with [Tauri 2](https://tauri.app):

- The screens in `app/` stay as they are. macOS shows them in its own WebKit, so Flash doesn't bundle Chromium.
- Everything that touches keys, the screen or input is in Rust.

The Electron app in `app/main.js` hasn't been deleted yet. Both builds read the same pages.

Status: **macOS only.** The build compiles for Apple Silicon and has been opened on a Mac. Voice and ChatGPT sign-in are new and haven't been tried on a Mac yet.

## Build and run on a Mac

You need Xcode's command line tools and Rust (from https://rustup.rs).

```bash
cargo install tauri-cli --version "^2" --locked
```

```bash
cd src-tauri && cargo tauri dev
```

To build `Flash.app` and a `.dmg` in `src-tauri/target/release/bundle/`:

```bash
cd src-tauri && cargo tauri build
```

The first time it runs, macOS asks for Accessibility and Screen Recording. Allow both in System Settings → Privacy & Security, then quit and reopen Flash. The default shortcut is a tap of fn.

Flash has no Dock icon. To quit it, click its icon in the menu bar and choose **Quit Flash**, or run `pkill -x flash`.

### Choosing an AI

- **ChatGPT:** sign in with your ChatGPT account. Requests count toward your plan. The first time, Flash downloads OpenAI's Codex program (version 0.178.0 from registry.npmjs.org, checked against its SHA-512) into its own folder. If Codex is already installed, Flash uses that copy instead. Codex runs with its shell, apps and web search turned off; Flash only gives it the `desktop` tool.
- **An API key:** pick a service (Claude, OpenAI, Google, xAI Grok, OpenRouter, DeepSeek, Mistral, Groq, Vercel), paste a key, then choose a model from the list the service returns.
- **Any other service:** type the address of any OpenAI-compatible API (for example `https://example.com/v1`) and its key, if it has one.

A Claude or SuperGrok subscription can't be used here, because their terms don't allow third-party apps. Use an API key for those services instead.

### Opening apps and websites

"Open YouTube", "go to github.com" and "hey, can you open Claude Code?" run at once, without the AI. A website opens in a new tab of your usual browser and never replaces the page you're on. The AI can do the same. Flash only accepts a site's name over https (no pages, searches, sign-ins or ports, and nothing on your own network). The apps and well-known sites are fixed lists in `core/src/commands.rs`. Apps in your Applications folders also open, when you name them (see Voice). "Claude Code" opens the Claude app, or claude.ai if the app isn't installed.

### Clicking by name

The AI says which button it means and where it is. Flash asks macOS (Accessibility) for the buttons in that window and looks for the name first. An exact name wins over "Send button", which wins over the start of a longer name. If several match, the place has to be inside exactly one of them. If that doesn't settle it, nothing is clicked and the AI looks again. A click without a name that lands within 8 points of one small button counts for that button.

Flash's pointer glides to the button on a curve, outlines it and dips as it presses. With "Reduce motion" on it goes straight there. After typing or switching something, Flash reads it back. History shows "Checked" for that, "Changed" when only the screen changed, and "Not sure" otherwise.

### Reading the page

With each picture the AI gets what the app says is in its front window (`core/src/page.rs`): up to 160 controls with their names and places, and up to 6,000 characters of visible text. That's how it knows which Discord server an icon stands for. Entries in sidebars and trees count as controls. Controls outside the visible part are listed without a place; a click on one scrolls there and the AI looks again before anything is clicked. Settings → More → Share button names turns all of it off.

Chrome and Electron apps describe their pages only after someone asks. Flash asks when a request starts, and not again within ten seconds, because Electron starts two seconds after the last time it was asked. Before each look Flash waits for a page that's still loading: 8 seconds at most after opening a website, 3 otherwise. `cargo tauri dev` prints `flash: read … controls and … texts in … ms`.

### Working in the background

Go to another app and Flash carries on in the first one. It presses buttons through Accessibility and sends keys, clicks and scrolling to that app's window only. Some apps ignore input while they're behind. Flash then says it isn't sure, and never clicks twice. Typing in the app Flash works in still stops it; typing elsewhere doesn't. Settings → More → Work in the background turns this off.

### What the AI gets to see

Before a picture is sent, Flash paints over password fields, card numbers, codes and keys, and the apps chosen in Settings → Privacy. "Show only one app" covers all others. If the check fails, no picture is sent. Settings → History → What your AI saw shows the last picture as it was sent. It's only kept in memory.

### Without the AI

- "Tell me when it's done", "Tell me when it says Ready", "Tell me when this changes": Flash reads the app's own texts once a second, for two hours at most, and tells you. "Stop waiting" ends it.
- "Undo this task" puts back what Flash typed or switched, newest first, and only where the app still shows exactly that.
- Settings → More → Show it once: do a task, and saying its name repeats it by button names. Up to 50 tasks of 60 steps. Passwords are never saved, and steps that matter ask again.
- Spanish works too: "Abre la calculadora", "Baja un poco", "Pulsa Comando A", "Escribe “Hola”", "Avísame cuando termine", "Deshaz la tarea". `core/src/spanish.rs` turns each one into the English command, so both do the same.

### Languages

Settings → More → App language: Automatic, English or Español. The pages use `app/i18n.js`. Messages from Rust are written in English and changed in one place just before they're shown, with `core/src/es.txt`. A test fails if a message is missing there. What the AI answers is never changed.

### When the AI's plan doesn't fit

- Flash's own windows are left out of every picture, and a click under the bar goes through it.
- If the target changed before a click, nothing is clicked. The AI gets a new picture and decides again, with the same checks and questions. After the second time in one request, Flash pauses.
- If the AI names a place outside the screen or an unknown action, nothing runs. It's told why and can try again twice.

### Speed

- **Flash starts before the answer is finished.** With an API key or your own server, the answer arrives in pieces, and each step runs as soon as it's complete. In a test with a slow stand-in server, the first step ran while the answer was still being written. Steps that ask you something wait for the whole answer. If the answer breaks off, Flash stops and says that some steps may be done. ChatGPT (Codex) sends its steps in one piece, so there Flash starts when they arrive.
- Claude models (any service, by the model's name) are asked for places in the screenshot's own pixels, because they point poorly from 0 to 1000. Other models keep 0 to 1000. The screenshot has one pixel per point of the screen, at most 1920.
- If a service refuses a request, the message in the bar includes the reason the service gave, without your key.
- Typing while Flash works stops it, quietly. Keys that Flash sends itself don't count.
- Every request to an OpenAI-compatible service asks for `reasoning_effort: "low"`, so models that think before answering (such as Claude Haiku 5.5) answer sooner. A service that refuses a request (400 or 422) did nothing with it, so Flash asks again without that field, and then once more with only the most common fields. If leaving out the field helped, Flash leaves it out for that address until it quits. The reason the service gave is printed by `cargo tauri dev`, without your key.
- When a batch of steps surely finishes the request (opening an app, a shortcut, typing, scrolling), the model can mark it `done` and Flash ends without another screenshot and another answer. Clicks, and anything that sends, pays, deletes, moves, runs or agrees, are always checked on a new screenshot. Opening something never ends a request with more than one part.
- Flash compares several pictures of the screen around each click. Development builds are optimized too (`profile.dev` in `Cargo.toml`), because without that one picture took almost three seconds to prepare in a test. The first `cargo tauri dev` after this change takes a few minutes to compile.
- `cargo tauri dev` prints how long each part took: `flash: screen in … ms`, `flash: <service> answered in … ms` and `flash: acted in … ms`.

### Shortcut and moving the bar

Settings → Shortcut and name → Change, then press the keys. A shortcut can be a modifier key with another key (⌃Space, ⌥⌘K), or modifier keys tapped on their own: fn, ⌃, ⌥, ⌘, or several together such as ⌃⌥. A tap means pressing and letting go within half a second with no other key or click in between, so ⌘C, ⌘Tab and ⌘-click never open Flash. A modifier pressed while you are typing never counts: not within 1.5 seconds after another key (0.4 in Flash itself), and not when another key follows within 0.15 seconds. Caps Lock never does. To notice keys that macOS hides from apps, Flash reads how many keys and buttons were pressed, never which. Taps in other apps are only seen once Accessibility is allowed. When the shortcut fires, `cargo tauri dev` prints `flash: … tapped` or `flash: shortcut pressed`, which helps find what opened or hid the bar.

fn is the default. If you chose another shortcut before, Flash keeps it. For fn, set System Settings → Keyboard → "Press 🌐 key to" to "Do Nothing", or macOS will also open its own emoji or dictation panel.

Drag the bar from anywhere to move it: its icon, its edges, or the text field (the field moves the bar once the pointer travels a few points while held, so a click still places the cursor). Buttons and Settings stay clickable. The bar stays where you put it until Flash quits, also when it grows, hides or opens again.

### Who has the keyboard

The app you're using keeps the keyboard. Opening Flash, talking to it and its answers never take it, so what you type always goes where you were typing. To type to Flash, click its text field. Settings also takes the keyboard, because it has fields to fill in. Click anywhere else, send the request or hide the bar, and Flash can't get the keyboard until you click its field again.

macOS brings Flash to the front when it starts, and when you click one of its buttons or drag it. Flash then goes straight back to the app you used last. If that app has quit, it's the Finder. Under `cargo tauri dev`, the terminal it was started from never counts as that app. In a built `Flash.app`, a terminal is an app like any other.

Nothing shows until you press the shortcut. It opens the bar and starts listening (Settings → Voice → "Start listening when Flash opens" turns that off). Pressed again, it closes the bar, and stops listening and any request that's running. Flash never opens the bar by itself, with two exceptions: setup the first time, and when the shortcut is a tap of modifier keys but Accessibility is off, because macOS then hides the tap from Flash.

### Name

Settings → Shortcut and name lets you give Flash a name, such as "Jarvis". Start a request with it ("Jarvis, open Safari") and the name is left out of the request. The AI is also told what you call it.

### Voice

Press the shortcut, or the microphone in the bar. Flash records the microphone itself (AVAudioEngine), not in a web page. Hiding the bar stops listening. Your Mac turns speech into text by itself (Apple's on-device speech recognition), and the sound is never saved.

Flash keeps listening after each request, also when one fails, so the next one can just be said. Words said while "Done" or a note is showing start the next request. Press Stop or Esc to stop listening. A request ends after two seconds of quiet, so you can stop to think. A click or a cough doesn't count as speaking, and words from before a pause are kept. The longest request is 55 seconds. Flash measures how loud the room is, so a fan or an air conditioner counts as quiet too. If macOS stops the microphone (for example when headphones are plugged in), Flash starts it again within 3 seconds.

By default Flash refuses a language that has no on-device model, so the sound is never sent anywhere. Settings → Voice → "Use Apple's online recognition" (off by default) lets Apple's servers do it for such a language: the sound then goes to Apple while Flash listens. When the Mac has the model, Flash always uses it, even with this on.

With both languages, the one you spoke last listens first. If it isn't clearly right, the other one hears the same sound again and the likelier text counts. That takes a moment longer, and at most 4 seconds. The sound stays in memory until then. A language your Mac has no speech model for is left out, and the terminal says so (`flash: not listening for …`).

**Names.** Flash tells the recognizer which names to expect: the projects in `PROJECTS` in `core/src/names.rs`, the name you gave Flash, and the apps in your Applications folders, up to 100. When the recognizer has several ideas, one with a known name wins. Then Flash corrects what is still wrong, such as "grog build" or "open curser". The bar, commands and your AI only get the corrected text. To add a project, add it to `PROJECTS`, and what it's heard as to `HEARD`.

**Opening apps.** "Open Cursor" or "Abre Cursor" opens any app in your Applications folders without an AI. In a longer request, the AI may open an installed app only if you named it. The list of apps stays on your Mac.

macOS asks twice: once for the microphone, then once for speech recognition.

When voice can't start, the bar says what's missing and offers "Fix it". That opens a check in setup (also at Settings → Voice → "Fix voice problems") that goes through the microphone permission, speech recognition, a connected microphone and the speech model for your language. Each problem has a button that fixes it: allow, open the right System Settings page (Microphone, Speech Recognition, Sound or Keyboard), switch to a language the Mac already has, or use Apple's online recognition. Flash checks again every 1.5 seconds, so it carries on by itself once Dictation's download ends or a switch is turned on. When Flash opens by itself and voice can't start, it stays quiet. In Settings → Voice → Language, "Automatic" is the default. On a Mac in English or Spanish it listens for both. On any other it follows your Mac's language.

Tests for the logic that doesn't need a screen (commands, costs, review rules, providers, settings) run on any system:

```bash
cd src-tauri/core && cargo test
```

## Layout

| Path                                                          | What it does                                                 | Port of                                               |
| ------------------------------------------------------------- | ------------------------------------------------------------ | ----------------------------------------------------- |
| `core/src/commands.rs`                                        | Built-in commands, shortcuts, step validation                | `commands.js`, `shortcuts.js`                         |
| `core/src/cost.rs`                                            | What each step could cost the person                         | `controls/cost.js`                                    |
| `core/src/review.rs`                                          | When to ask, the question text, the patch check              | `controls/review.js`, `question.js`, `guard.js`       |
| `core/src/providers.rs`                                       | AI services, endpoints, models                               | `providers.js`                                        |
| `core/src/connection.rs`                                      | Switching AI and storing its key                             | `connections.js`                                      |
| `core/src/options.rs`                                         | Settings validation                                          | `options.js`                                          |
| `core/src/presets.rs`                                         | Services on the "API key" screen                             | `providers.js`                                        |
| `core/src/chatgpt.rs`                                         | ChatGPT model list, sign-in check, unpacking Codex           | `codex.js`, `connector.js`                            |
| `core/src/names.rs`                                           | Names speech recognition gets wrong, and installed apps      | –                                                     |
| `core/src/speech.rs`                                          | Where a spoken request starts and ends, resampling to 16 kHz | `speech.js`                                           |
| `core/src/focus.rs`                                           | Who has the keyboard, and what the shortcut does             | new                                                   |
| `core/src/controls.rs`                                        | Which button a name means                                    | `controls/map.js`                                     |
| `core/src/secrets.rs`                                         | What to cover in a picture                                   | new                                                   |
| `core/src/stream.rs`                                          | Reading an answer while it arrives                           | `chat-stream.js`                                      |
| `core/src/pointer.rs`                                         | The way Flash's pointer moves                                | new                                                   |
| `core/src/told.rs`                                            | What the request already said to send or press               | new                                                   |
| `core/src/asks.rs`                                            | "Tell me when…", "Undo this task"                            | new                                                   |
| `core/src/flows.rs`, `src/teach.rs`                           | Tasks you show once                                          | new                                                   |
| `core/src/history.rs`                                         | The list of tasks and the report                             | new                                                   |
| `core/src/spanish.rs`, `core/src/words.rs`, `core/src/es.txt` | Spanish commands and messages                                | new                                                   |
| `core/src/taps.rs`                                            | Shortcuts made only of modifier keys                         | new                                                   |
| `core/src/agent.rs`                                           | Instructions, messages, replies, the `desktop` tool          | `openai.js`, `chat-completions.js`, `conversation.js` |
| `src/engine.rs`                                               | The ask → check → act loop, stop and takeover                | `main.js` (execute)                                   |
| `src/engine/ask.rs`                                           | Requests to an OpenAI-compatible service, and starting early | `chat-completions.js`                                 |
| `src/engine/act.rs`                                           | One step: aim, check, ask, do it, look again, undo           | `controls/guard.js`                                   |
| `src/engine/watch.rs`, `src/engine/flow.rs`                   | Waiting for something, and repeating a task                  | new                                                   |
| `src/platform/mac/ax.rs`                                      | Buttons, fields and texts through Accessibility              | `controls/mac.js`                                     |
| `src/engine/chatgpt.rs`                                       | Requests through ChatGPT                                     | `codex.js`                                            |
| `src/codex.rs`                                                | Installing and running Codex                                 | `connector.js`, `codex.js`                            |
| `src/voice.rs`, `src/voice/apple.rs`                          | Microphone permission, recording, speech to text             | `speech.js`, `whisper.js`, `permissions.js`           |
| `src/modifiers.rs`                                            | Watching for modifier-key taps                               | new                                                   |
| `src/review_window.rs`                                        | The approval window                                          | `controls/review-preload.js`                          |
| `src/platform/mac.rs`                                         | Mouse, keyboard, scroll, front app, permissions              | `native.js`                                           |
| `src/capture.rs`                                              | Screenshots                                                  | renderer capture in `main.js`                         |
| `src/store.rs`                                                | `preferences.json` and the Keychain                          | `settings.js`                                         |
| `src/lib.rs`                                                  | Windows, tray, shortcut, open at login, the bridge           | `main.js`, `setup-window.js`                          |
| `bridge/*.js`                                                 | `window.sky` for each window                                 | `preload.js`, `setup-preload.js`                      |

## What stays the same

- **Each window keeps its own list.** The bar, setup and approval windows can each call only the names their Electron preload allowed. Rust checks the window's label on every call.
- **Only a real person can approve.** That means a real click on the approval window, or ⌘⇧↩ after the text has been read and at least 400 ms after the window appeared. The approval window stays out of screenshots. After 24 s with no answer, the action is cancelled.
- **Every step is checked before it runs.** With ChatGPT, the whole batch is checked before the first step. When steps start early, each one is checked on its own, and a wrong one stops the rest. Before any input, Flash rechecks cancellation, focus, typing, the mouse and the target on screen. Moving the mouse or typing takes over and stops Flash.
- **Keys stay out of reach.**
  - Keys live in the macOS Keychain (service `app.flash.desktop`), and `preferences.json` only notes that one exists.
  - At start, Flash removes `*_API_KEY` variables from its own environment, so apps it opens don't inherit them.
  - A key for your own server only works with the address it was saved for.
- **Some things always ask.** Paying, typing into a password field and signing ask even with "Never".
- **An order isn't questioned.** "Send this to Ana" or "press Install" allows that one step (`core/src/told.rs`). Without such words, Flash asks as before.
- **No shell.** Apps, folders and websites open through `/usr/bin/open`, with fixed names or a checked site name. Other screen text and model replies never reach a command line.
- **No page can use the microphone or camera.** Voice records in Rust; every window refuses a page's request.
- **Sound goes to Apple only if you turn on "Use Apple's online recognition"**, and only for a language the Mac has no speech model for. System Settings pages that setup can open are a fixed list in Rust.

## Not ported yet

These show a "not in the Rust build yet" message or are hidden:

- Answering a question by voice, and AI services that hear you directly (OpenAI Realtime, Gemini Live, MiniCPM Live). Voice always turns speech into text on the Mac first.
- AI running on this Mac: Flash on this Mac, Ollama, MonstarX Studio.
- Numbers on buttons, and on-screen labels.
- Updates, recording, typed workflows, the coach and helper windows, and Korean and Chinese.
- Checking which of a service's models can see pictures.
- Windows and Linux.
- Your settings and keys from the Electron build aren't copied over. Set Flash up again once.

Flash answers to "Flash, …" at the start of a request, and to the name you give it in Settings.

## Checks run

On Linux, with a cross-compile for `aarch64-apple-darwin`:

- `cargo check` and `cargo clippy` on the whole workspace: clean.
- `cargo fmt --check`: clean.
- `cargo test` in `core`: 146 passed. `cargo test -p flash`: 4 passed, with a slow stand-in server that shows the first step running before the answer ends.
- `npm run check`: formatting and all tests of the shared pages.
- Every new page in English and Spanish in Chromium, with made-up data.
- The Linux build in a virtual display with real key presses and clicks: opening the bar, a Spanish command, History, one task, Delete all with its second press, switching the app language and copying a report.
- `npm run smoke` stops in the setup part, because `scripts/smoke-setup.js` still opens the old "key" page. It did so before these changes too.
- Prettier on the changed pages and bridges: clean.
- The Linux build, run in a virtual display: the setup screen, the bar and its icon, typing in the bar, dragging the bar by its text field (the text is kept and the bar stays put while typing, hiding and opening again), and the voice check screen with a simulated missing speech model. Linux uses WebKitGTK, not the Mac's WebKit, so this doesn't prove the Mac behaves the same.

Not run yet: reading pages in real apps, real input, background work, clicking by name, covering passwords, undo, "Tell me when…", Show it once, reading aloud, screen capture, the Keychain, ChatGPT sign-in, voice and a live AI request. These need a Mac.

New dependencies since phase 1: `sha2`, `flate2` and `tar` (checking and unpacking Codex), and `objc2-speech`, `objc2-avf-audio`, `objc2-av-foundation` and `block2` (Apple's speech recognition and microphone permission).

To cross-check from Linux like this, set `CC_aarch64_apple_darwin=clang` and `AR_aarch64_apple_darwin=llvm-ar-18`. Don't set them on a Mac.
