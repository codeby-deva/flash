# Flash in Rust (Tauri)

This folder is the Rust build of Flash. It replaces Electron with [Tauri 2](https://tauri.app):

- The screens in `app/` stay as they are. macOS shows them in its own WebKit, so Flash doesn't bundle Chromium.
- Everything that touches keys, the screen or input is in Rust.

The Electron app in `app/main.js` hasn't been deleted yet. Both builds read the same pages.

Status: **phase 1, macOS only.** The build compiles for Apple Silicon. Nobody has run it on a Mac yet, so expect rough edges the first time.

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

The first time it runs, macOS asks for Accessibility and Screen Recording. Allow both in System Settings → Privacy & Security, then quit and reopen Flash. The default shortcut is ⌃Space.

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
| `core/src/agent.rs` | Instructions, messages, replies, the `desktop` tool | `openai.js`, `chat-completions.js`, `conversation.js` |
| `src/engine.rs` | The ask → check → act loop, stop and takeover | `main.js` (execute) |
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
- **No shell.** Apps and folders open through `/usr/bin/open` with fixed names. Screen text and model replies never reach a command line.

## Not ported yet

These show a "not in the Rust build yet" message or are hidden:

- Voice: speech in and out, Whisper, OpenAI Realtime, Gemini Live (direct or through OpenRouter), MiniCPM Live.
- ChatGPT sign-in (Codex).
- AI running on this Mac: Flash on this Mac, Ollama, MonstarX Studio.

The connections that work are API keys for OpenAI, Google, OpenRouter, Vercel, DeepSeek and TrustedRouter, plus your own OpenAI-compatible server.
- The numbered controls map (Accessibility tree), on-screen labels and OCR.
- Updates, recording, workflows, the coach and helper windows, and other languages. The Rust build uses English only.
- Model lists from each service (you type the model name), and checking which of your server's models can see pictures.
- Windows and Linux.
- Your settings and keys from the Electron build aren't copied over. Set Flash up again once.

Flash also answers to "Flash, …" as well as "Open Sky, …".

## Checks run

On Linux, with a cross-compile for `aarch64-apple-darwin`:

- `cargo check` and `cargo clippy` on the whole workspace: clean.
- `cargo fmt --check`: clean.
- `cargo test` in `core`: 25 passed.
- Prettier on the changed pages and bridges: clean.

Not run yet: launching the app, real input, screen capture, the Keychain and a live AI request. These need a Mac.

To cross-check from Linux like this, set `CC_aarch64_apple_darwin=clang` and `AR_aarch64_apple_darwin=llvm-ar-18`. Don't set them on a Mac.
