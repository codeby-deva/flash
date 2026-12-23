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

"Open YouTube", "go to github.com" and "hey, can you open Claude Code?" run at once, without the AI. A website opens in a new tab of your usual browser and never replaces the page you're on. The AI can do the same. Flash only accepts a site's name over https (no pages, searches, sign-ins or ports, and nothing on your own network). The apps and well-known sites are fixed lists in `core/src/commands.rs`. "Claude Code" opens the Claude app, or claude.ai if the app isn't installed.

### When the AI's plan doesn't fit

- Flash's own windows are left out of every picture, and a click under the bar goes through it.
- If the target changed before a click, nothing is clicked. The AI gets a new picture and decides again, with the same checks and questions. After the second time in one request, Flash pauses.
- If the AI names a place outside the screen or an unknown action, nothing runs. It's told why and can try again twice.

### Speed

- Claude models (any service, by the model's name) are asked for places in the screenshot's own pixels, because they point poorly from 0 to 1000. Other models keep 0 to 1000. The screenshot has one pixel per point of the screen, at most 1920.
- If a service refuses a request, the message in the bar includes the reason the service gave, without your key.
- Typing while Flash works stops it, quietly. Keys that Flash sends itself don't count.
- Every request to an OpenAI-compatible service asks for `reasoning_effort: "low"`, so models that think before answering (such as Claude Haiku 5.5) answer sooner. A service that refuses a request (400 or 422) did nothing with it, so Flash asks again without that field, and then once more with only the most common fields. If leaving out the field helped, Flash leaves it out for that address until it quits. The reason the service gave is printed by `cargo tauri dev`, without your key.
- When a batch of steps surely finishes the request (opening an app, a shortcut, typing, scrolling), the model can mark it `done` and Flash ends without another screenshot and another answer. Clicks, and anything that sends, pays, deletes, moves, runs or agrees, are always checked on a new screenshot.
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

macOS asks twice: once for the microphone, then once for speech recognition.

When voice can't start, the bar says what's missing and offers "Fix it". That opens a check in setup (also at Settings → Voice → "Fix voice problems") that goes through the microphone permission, speech recognition, a connected microphone and the speech model for your language. Each problem has a button that fixes it: allow, open the right System Settings page (Microphone, Speech Recognition, Sound or Keyboard), switch to a language the Mac already has, or use Apple's online recognition. Flash checks again every 1.5 seconds, so it carries on by itself once Dictation's download ends or a switch is turned on. When Flash opens by itself and voice can't start, it stays quiet. In Settings → Voice → Language, Flash listens for English until you choose Spanish or "Automatic", which follows your Mac's language.

Tests for the logic that doesn't need a screen (commands, costs, review rules, providers, settings) run on any system:

```bash
cd src-tauri/core && cargo test
```

## Layout

| Path | What it does | Port of |
|---|---|---|
| `core/src/commands.rs` | Built-in commands, shortcuts, step validation | `commands.js`, `shortcuts.js` |
| `core/src/cost.rs` | What each step could cost the person | `controls/cost.js` |
| `core/src/review.rs` | When to ask, the question text, the patch check | `controls/review.js`, `question.js`, `guard.js` |
| `core/src/providers.rs` | AI services, endpoints, models | `providers.js` |
| `core/src/connection.rs` | Switching AI and storing its key | `connections.js` |
| `core/src/options.rs` | Settings validation | `options.js` |
| `core/src/presets.rs` | Services on the "API key" screen | `providers.js` |
| `core/src/chatgpt.rs` | ChatGPT model list, sign-in check, unpacking Codex | `codex.js`, `connector.js` |
| `core/src/speech.rs` | Where a spoken request starts and ends, resampling to 16 kHz | `speech.js` |
| `core/src/focus.rs` | Who has the keyboard, and what the shortcut does | new |
| `core/src/taps.rs` | Shortcuts made only of modifier keys | new |
| `core/src/agent.rs` | Instructions, messages, replies, the `desktop` tool | `openai.js`, `chat-completions.js`, `conversation.js` |
| `src/engine.rs` | The ask → check → act loop, stop and takeover | `main.js` (execute) |
| `src/engine/chatgpt.rs` | Requests through ChatGPT | `codex.js` |
| `src/codex.rs` | Installing and running Codex | `connector.js`, `codex.js` |
| `src/voice.rs`, `src/voice/apple.rs` | Microphone permission, recording, speech to text | `speech.js`, `whisper.js`, `permissions.js` |
| `src/modifiers.rs` | Watching for modifier-key taps | new |
| `src/review_window.rs` | The approval window | `controls/review-preload.js` |
| `src/platform/mac.rs` | Mouse, keyboard, scroll, front app, permissions | `native.js` |
| `src/capture.rs` | Screenshots | renderer capture in `main.js` |
| `src/store.rs` | `preferences.json` and the Keychain | `settings.js` |
| `src/lib.rs` | Windows, tray, shortcut, open at login, the bridge | `main.js`, `setup-window.js` |
| `bridge/*.js` | `window.sky` for each window | `preload.js`, `setup-preload.js` |

## What stays the same

- **Each window keeps its own list.** The bar, setup and approval windows can each call only the names their Electron preload allowed. Rust checks the window's label on every call.
- **Only a real person can approve.** That means a real click on the approval window, or ⌘⇧↩ after the text has been read and at least 400 ms after the window appeared. The approval window stays out of screenshots. After 24 s with no answer, the action is cancelled.
- **The whole batch is checked first.** A batch is validated before the first step. Before any input, Flash rechecks cancellation, focus, typing, the mouse and the target on screen. Moving the mouse or typing takes over and stops Flash.
- **Keys stay out of reach.**
  - Keys live in the macOS Keychain (service `app.flash.desktop`), and `preferences.json` only notes that one exists.
  - At start, Flash removes `*_API_KEY` variables from its own environment, so apps it opens don't inherit them.
  - A key for your own server only works with the address it was saved for.
- **No shell.** Apps, folders and websites open through `/usr/bin/open`, with fixed names or a checked site name. Other screen text and model replies never reach a command line.
- **No page can use the microphone or camera.** Voice records in Rust; every window refuses a page's request.
- **Sound goes to Apple only if you turn on "Use Apple's online recognition"**, and only for a language the Mac has no speech model for. System Settings pages that setup can open are a fixed list in Rust.

## Not ported yet

These show a "not in the Rust build yet" message or are hidden:

- Spoken replies, answering a question by voice, and AI services that hear you directly (OpenAI Realtime, Gemini Live, MiniCPM Live). Voice always turns speech into text on the Mac first.
- AI running on this Mac: Flash on this Mac, Ollama, MonstarX Studio.
- The numbered controls map (Accessibility tree), on-screen labels and OCR.
- Updates, recording, workflows, the coach and helper windows, and other languages. The Rust build uses English only.
- Checking which of a service's models can see pictures.
- Windows and Linux.
- Your settings and keys from the Electron build aren't copied over. Set Flash up again once.

Flash answers to "Flash, …" at the start of a request, and to the name you give it in Settings.

## Checks run

On Linux, with a cross-compile for `aarch64-apple-darwin`:

- `cargo check` and `cargo clippy` on the whole workspace: clean.
- `cargo fmt --check`: clean.
- `cargo test` in `core`: 79 passed.
- Prettier on the changed pages and bridges: clean.
- The Linux build, run in a virtual display: the setup screen, the bar and its icon, typing in the bar, dragging the bar by its text field (the text is kept and the bar stays put while typing, hiding and opening again), and the voice check screen with a simulated missing speech model. Linux uses WebKitGTK, not the Mac's WebKit, so this doesn't prove the Mac behaves the same.

Not run yet: real input, screen capture, the Keychain, ChatGPT sign-in, voice and a live AI request. These need a Mac.

New dependencies since phase 1: `sha2`, `flate2` and `tar` (checking and unpacking Codex), and `objc2-speech`, `objc2-avf-audio`, `objc2-av-foundation` and `block2` (Apple's speech recognition and microphone permission).

To cross-check from Linux like this, set `CC_aarch64_apple_darwin=clang` and `AR_aarch64_apple_darwin=llvm-ar-18`. Don't set them on a Mac.
