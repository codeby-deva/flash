// Settings, one page at a time inside the bar. Changes apply at once. If one
// can't be saved, the control goes back and the page says why.
let page = "";
const here = () =>
  tr(
    prefs.platform === "darwin"
      ? "this Mac"
      : prefs.platform === "win32"
        ? "this PC"
        : "this computer",
  );
const set = async (name, value) =>
  applyPrefs(await sky.invoke("set", name, value));
// Run something from a page and show its problem there, not over it.
const attempt = (fn) => async (value) => {
  $("settings").querySelector(".problem")?.remove();
  try {
    await fn(value);
  } catch (error) {
    const text = tr(reason(error));
    $("settings").append(h("p.problem", { role: "alert" }, text));
    throw error;
  }
};
const quietly = (fn) => (value) => attempt(fn)(value).catch(() => {});
const languageName = (id) => {
  const entry = prefs.languages.find((l) => l.id === id);
  return entry?.native || entry?.label || tr("Automatic");
};
const askNames = {
  matters: "Moving, sending, buying, deleting",
  all: "Every click and keystroke",
  never: "Never asks",
  own: "Only payments, passwords and signatures",
};
function accessRows() {
  const { input, screen, mic } = prefs.permissions;
  const fix = (action) => () =>
    prefs.platform === "darwin" && action !== "mic"
      ? sky.invoke("openSetup", "access").catch(fail)
      : sky.invoke("permissions", action).then(watchAccess, fail);
  const rows = [];
  const add = (title, detail, state, action) => {
    const off = ["allow", "settings", "help", "restricted"].includes(state);
    rows.push({
      off,
      node: off
        ? h(
            "button.ln",
            { onclick: fix(action), disabled: state === "restricted" },
            h("span.st.no"),
            words(
              title,
              state === "restricted"
                ? tr("Turned off by whoever manages this computer")
                : detail,
            ),
            h(
              "span.r",
              null,
              h(
                "span.btn.sec.sm",
                null,
                tr(state === "help" ? "Help" : "Turn on"),
              ),
            ),
          )
        : row(title, detail, tr("On"), "ok"),
    });
  };
  if (prefs.voice) add(tr("Microphone"), tr("To hear you"), mic, "mic");
  if (prefs.platform === "win32") return rows;
  const action = prefs.platform === "linux" ? "help" : "input";
  add(
    tr("Click and type"),
    tr("Only when you ask for something"),
    input,
    action,
  );
  add(
    tr("See your screen"),
    tr("To find the right button"),
    screen,
    prefs.platform === "linux" ? "help" : "screen",
  );
  return rows;
}
// Access changes in System Settings. Notice when people come back.
async function watchAccess() {
  applyPrefs(await sky.invoke("settings"));
}
window.addEventListener("focus", () => {
  if (page === "access" || page === "main") watchAccess().catch(() => {});
});

function aiLine() {
  if (!prefs.configured) return tr("Not set up yet");
  const name = modelName(prefs.model);
  return tr(serviceName(prefs.provider)) + (name ? ", " + name : "");
}
function aiStatus() {
  const id = prefs.provider;
  if (id === "chatgpt") return tr("Signed in");
  if (["here", "ollama", "studio", "minicpm"].includes(id))
    return tr("On {computer}", { computer: here() });
  const saved = prefs.credentials[id];
  if (id === "custom") return prefs.customBaseUrl;
  return saved?.env
    ? tr("Key from {variable}", { variable: saved.env })
    : tr("Key saved on {computer}", { computer: here() });
}
// Where the sound goes. Only ChatGPT works both ways without a live
// conversation, so only there it's a choice.
function hearing() {
  const computer = { computer: here() };
  if (prefs.provider !== "chatgpt")
    return tip(
      prefs.hears === "ai"
        ? tr("{service} hears you directly while you talk.", {
            service: tr(serviceName(prefs.provider)),
          })
        : tr(
            "Speech is turned into text on {computer}. The sound is never saved or sent.",
            computer,
          ),
    );
  return (
    prefs.voice &&
    toggles(
      tr("Turn speech into text on {computer}", computer),
      tr(
        prefs.hears === "here"
          ? "The sound is never saved or sent"
          : "Off. ChatGPT hears you directly.",
      ),
      prefs.hears === "here",
      attempt((on) => set("localVoice", on)),
    )
  );
}
const connect = (connection, model) =>
  sky.invoke("connect", { connection, model }).then(applyPrefs);

// Identify the destination even when a model or permission changes the rows.
const section = (name, title, detail, props) =>
  opens(title, detail, () => go(name), { ...props, "data-page": name });

const pages = {
  main() {
    const off = accessRows().some((r) => r.off);
    const places =
      prefs.platform === "darwin" ? ["Menu bar", "Dock"] : ["Tray", "Taskbar"];
    return [
      section("ai", tr("Your AI"), aiLine()),
      section(
        "voice",
        tr("Voice"),
        !prefs.voice
          ? tr("Off")
          : prefs.hears === "ai"
            ? tr("Heard by {service}", {
                service: tr(serviceName(prefs.provider)),
              })
            : tr("Turned into text on {computer}", { computer: here() }),
      ),
      section(
        "ask",
        tr("Ask before"),
        tr(
          askNames[
            prefs.own && prefs.reviewMode === "never" ? "own" : prefs.reviewMode
          ],
        ),
      ),
      ...ownMain(),
      section(
        "access",
        tr("Access"),
        tr(off ? "Something is off" : "Everything is on"),
        { warn: off },
      ),
      section(
        "shortcut",
        tr("Shortcut and name"),
        prefs.shortcutKeys.join(" ") || tr("Not set"),
        { warn: !prefs.shortcutKeys.length && !prefs.shortcutFixed },
      ),
      prefs.platform !== "linux" &&
        row(
          tr("Show Flash in"),
          "",
          segments(
            tr("Show Flash in"),
            [
              ["bar", tr(places[0])],
              ["dock", tr(places[1])],
              ["both", tr("Both")],
            ],
            prefs.show,
            attempt((value) => set("show", value)),
          ),
        ),
      prefs.startAtLoginAvailable &&
        toggles(
          tr("Open at login"),
          "",
          prefs.startAtLogin,
          attempt((on) => sky.invoke("startAtLogin", on).then(applyPrefs)),
        ),
      section("more", tr("More"), "", {
        value: tr("Version {version}", { version: prefs.version }),
      }),
    ];
  },
  ai() {
    const service = serviceFor(prefs.provider);
    const chat = prefs.provider === "chatgpt";
    const list = chat
      ? chatModels.map((m) => ({ ...m, connection: "chatgpt" }))
      : (service?.models || []).filter((m) => !m.live || m.id === prefs.model);
    const current = prefs.provider + " " + prefs.model;
    const key = (m) => m.connection + " " + m.id;
    if (prefs.model && !list.some((m) => key(m) === current))
      list.push({
        connection: prefs.provider,
        id: prefs.model,
        name: modelName(prefs.model),
        detail: tr("The one you chose"),
      });
    const pair = livePair(prefs.provider);
    const live = isLive(prefs.provider);
    const name =
      (prefs.provider === "custom" && prefs.customService) ||
      tr(serviceName(prefs.provider));
    return [
      section(
        "switch",
        name,
        prefs.configured ? aiStatus() : tr("Not set up yet"),
        { value: tr("Switch") },
      ),
      list.length > 0 && h(".lab", null, tr("Model")),
      list.length > 0 &&
        choices(
          tr("Model"),
          list.map((m, i) => ({
            value: key(m),
            title: m.name,
            detail: tr(m.detail),
            badge: !i && list.length > 1 && !live && tr("Suggested"),
          })),
          current,
          attempt((value) => {
            const at = value.indexOf(" ");
            return connect(value.slice(0, at), value.slice(at + 1));
          }),
        ),
      (chat ||
        browsable.includes(prefs.provider) ||
        ["custom", "ollama"].includes(prefs.provider)) &&
        section("models", tr("More models"), ""),
      chat &&
        row(
          tr("Speed"),
          tr("Fast uses more of your plan"),
          segments(
            tr("Speed"),
            [
              ["", tr("Normal")],
              ["priority", tr("Fast")],
            ],
            prefs.speed === "ultrafast" ? "priority" : prefs.speed,
            attempt((value) => set("speed", value)),
          ),
        ),
      chat && prefs.own && planRow(),
      pair &&
        toggles(
          tr("Live conversation"),
          live
            ? tr("Your voice and screen go to {service} while you talk", {
                service: name,
              })
            : tr("Follows along as you talk. Costs more."),
          live,
          attempt((on) => {
            const next = on ? pair.live : pair.quiet;
            return connect(next.connection, next.id);
          }),
        ),
    ];
  },
  models() {
    const list = h("div", null, tip(tr("Looking…")));
    const find = h("input.find", {
      placeholder: tr("Search models"),
      "aria-label": tr("Search models"),
    });
    sky.invoke("models").then(
      (models) => {
        find.oninput = () => {
          const query = find.value.trim().toLowerCase();
          const shown = models
            .filter((m) => m.id.toLowerCase().includes(query))
            .slice(0, 60);
          list.replaceChildren(
            shown.length
              ? choices(
                  tr("Model"),
                  shown.map((m) => ({
                    value: m.id,
                    title: modelName(m.id),
                    detail: modelName(m.id) === m.id ? "" : m.id,
                  })),
                  prefs.model,
                  attempt(async (id) => {
                    await connect(prefs.provider, id);
                    go("ai");
                  }),
                )
              : tip(tr("Nothing found. Only models that can see are listed.")),
          );
        };
        find.oninput();
      },
      (error) => list.replaceChildren(tip(tr(reason(error)), "warn")),
    );
    return [find, list];
  },
  switch() {
    const setup = (step) => () => sky.invoke("openSetup", step).catch(fail);
    return [
      opens("ChatGPT", tr("Uses the plan you already have"), setup("chatgpt")),
      opens(
        tr("API key or any service"),
        tr("Claude, OpenAI, Google, xAI Grok, OpenRouter, your own server"),
        setup("any"),
      ),
      tip(tr("Your current AI stays connected until the new one works.")),
    ];
  },
  voice() {
    return [
      toggles(
        tr("Voice"),
        tr(prefs.voice ? "Say it instead of typing" : "You can still type"),
        prefs.voice,
        attempt((on) => set("voice", on)),
      ),
      section("language", tr("Language"), languageName(prefs.language)),
      prefs.voice &&
        toggles(
          tr("Start listening when Flash opens"),
          prefs.hears === "ai" &&
            tr(
              "Your voice and screen go to {service} until you stop. This can cost money.",
              { service: tr(serviceName(prefs.provider)) },
            ),
          prefs.autoListen,
          attempt((on) => set("autoListen", on)),
        ),
      prefs.voice &&
        prefs.platform === "darwin" &&
        toggles(
          tr("Use Apple’s online recognition"),
          tr(
            "Only for a language your Mac has no speech model for. Your voice then goes to Apple to become text.",
          ),
          prefs.voiceOnline,
          attempt((on) => set("voiceOnline", on)),
        ),
      prefs.own &&
        toggles(
          tr("Read answers aloud"),
          tr("With a voice from your Mac"),
          prefs.speak,
          attempt((on) => set("speak", on)),
        ),
      prefs.voice &&
        prefs.platform === "darwin" &&
        opens(
          tr("Fix voice problems"),
          tr("Checks each step and shows how to fix it"),
          () => sky.invoke("openSetup", "voice").catch(fail),
        ),
      hearing(),
    ];
  },
  language() {
    const find = h("input.find", {
      placeholder: tr("Search {count} languages", {
        count: prefs.languages.length,
      }),
      "aria-label": tr("Search languages"),
    });
    const list = h("div");
    const all = [
      {
        value: "auto",
        title: tr("Automatic"),
        // The Rust build starts in English and doesn't switch by itself.
        detail: prefs.languageDefault ? "" : tr("Switches as you do"),
        badge: !prefs.languageDefault && tr("Suggested"),
      },
      ...prefs.languages.map((l) => ({
        value: l.id,
        title: l.native || l.label,
        detail:
          l.whisper === false && prefs.hears === "here"
            ? tr("Typing only")
            : l.native && l.native !== l.label
              ? l.label
              : "",
      })),
    ];
    find.oninput = () => {
      const query = find.value.trim().toLowerCase();
      const shown = all.filter(
        (l) =>
          // Some have no name on this computer. A search by code finds them.
          (query || l.title !== l.value) &&
          (l.value + " " + l.title + " " + l.detail)
            .toLowerCase()
            .includes(query),
      );
      list.replaceChildren(
        shown.length
          ? choices(
              tr("Language"),
              shown,
              prefs.language,
              attempt((id) => set("language", id)),
            )
          : tip(tr("No language with that name.")),
      );
    };
    find.oninput();
    return [find, list];
  },
  ask() {
    const never = prefs.reviewMode === "never";
    return [
      choices(
        tr("Ask before"),
        [
          {
            value: "matters",
            title: tr("Only when it matters"),
            detail: tr("Moving, sending, buying, deleting or recording."),
            badge: tr("Suggested"),
          },
          {
            value: "all",
            title: tr("Every click and keystroke"),
            detail: tr("Slower. You approve each step."),
          },
          {
            value: "never",
            title: tr("Never"),
            detail: tr(
              prefs.own
                ? "Payments, passwords and signatures still ask."
                : "Flash acts without checking with you.",
            ),
          },
        ],
        prefs.reviewMode,
        attempt((mode) => set("reviewMode", mode)),
      ),
      tip(
        tr(
          never
            ? prefs.own
              ? "A wrong click could send or delete something. Stop still works at any time."
              : "A wrong click could send, buy or delete something. Stop still works at any time."
            : "You can always say or press Stop.",
        ),
        never && "warn",
      ),
    ];
  },
  access() {
    const note = tip(tr("The test stays on {computer}.", { computer: here() }));
    const test = btn("sec", tr("Test everything"), async () => {
      test.disabled = true;
      test.textContent = tr("Testing…");
      try {
        prefs.permissions = await sky.invoke("testAccess");
        note.textContent = tr("Tested just now. Everything works.");
        note.className = "tip ok";
      } catch (error) {
        note.textContent = tr(reason(error));
        note.className = "tip warn";
      } finally {
        test.disabled = false;
        test.textContent = tr("Test everything");
      }
    });
    return [...accessRows().map((r) => r.node), note, two(test)];
  },
  shortcut() {
    if (prefs.shortcutFixed)
      return [
        tip(
          tr(
            "Your desktop doesn’t let apps set this. Add a shortcut in its keyboard settings that opens Flash.",
          ),
        ),
      ];
    return [
      caps(prefs.shortcutKeys),
      tip(tr("Opens and hides Flash from any app.")),
      two(btn("sec", tr("Change"), () => recordShortcut())),
      ...nameField(),
    ];
  },
  more() {
    return [
      section(
        "commands",
        tr("What you can say"),
        tr("Quick commands that skip your AI"),
      ),
      section(
        "instructions",
        tr("Instructions"),
        tr("How Flash should work with you"),
      ),
      // Elsewhere Flash has its own pointer, so there is nothing to pause.
      prefs.platform === "linux" &&
        row(
          tr("Pause when I move the mouse"),
          "",
          segments(
            tr("Pause when I move the mouse"),
            [
              ["sensitive", tr("Easily")],
              ["standard", tr("Normal")],
              ["controller", tr("Less")],
            ],
            prefs.pointerMode,
            attempt((mode) => set("pointerMode", mode)),
          ),
        ),
      toggles(
        tr("Slower mouse"),
        tr("So you can follow along"),
        prefs.slow,
        attempt((on) => set("slow", on)),
      ),
      prefs.controlNames &&
        prefs.provider !== "minicpm" &&
        toggles(
          tr("Share button names"),
          prefs.own
            ? tr(
                "Your AI also gets the window’s text. Both can include private text.",
              )
            : tr("Helps your AI find things. Names can include private text."),
          prefs.shareControls,
          attempt((on) => set("shareControls", on)),
        ),
      ...ownMore(),
      section("updates", tr("Updates"), ""),
      opens(tr("Set up again"), "", () =>
        sky.invoke("openSetup", "welcome").catch(fail),
      ),
    ];
  },
  commands() {
    const own = prefs.languages.find((l) => l.id === prefs.language)?.examples;
    return [
      h(
        ".cmds",
        null,
        ...[
          ...(own && prefs.language !== "en" && prefs.locale !== prefs.language
            ? own.map((text) => ["“" + text + "”", ""])
            : []),
          ["“Scroll down”", "Any page"],
          ["“Open Calculator”", "Any app"],
          ["“Press Command A”", "Any keys"],
          ["“Type Hello”", "Where you’re typing"],
          ...(prefs.own
            ? []
            : [
                ["“Show numbers”", "Then “Click 6”"],
                ["“Point to the Search button”", ""],
              ]),
          ["“Take a screenshot”", "To the clipboard"],
          ...(prefs.own
            ? [
                ["“Tell me when it’s done”", "Watches for you"],
                ["“Undo this task”", "What Flash typed"],
              ]
            : [["“Record 10”", "Seconds of video"]]),
        ].map(([say, what]) =>
          h("div", null, h("bdi", null, tr(say)), h("span", null, tr(what))),
        ),
      ),
      tip(tr("These happen right away, without your AI.")),
    ];
  },
  instructions() {
    const area = h("textarea.area", {
      "aria-label": tr("Instructions"),
      placeholder: tr("For example: use metric units, and keep emails short."),
      maxlength: 3000,
      dir: "auto",
    });
    area.value = prefs.preferences;
    return [
      area,
      tip(
        tr("Sent to {service} with your requests. Don’t put passwords here.", {
          service: tr(serviceName(prefs.provider)),
        }),
      ),
      two(
        btn(
          "pri",
          tr("Save"),
          quietly(async () => {
            await set("preferences", area.value);
            go("more");
          }),
        ),
      ),
    ];
  },
  updates() {
    return [
      row("Flash " + prefs.version, prefs.updateProgress, ""),
      prefs.packaged &&
        toggles(
          tr(prefs.updatesItself ? "Update automatically" : "Check every day"),
          "",
          prefs.automaticUpdates,
          attempt((on) => set("automaticUpdates", on)),
        ),
      two(
        btn(
          "sec",
          tr("Check now"),
          quietly(() => sky.invoke("checkUpdates")),
        ),
      ),
    ];
  },
  ...ownPages,
};
const titles = {
  ai: ["Your AI", "main"],
  models: ["More models", "ai"],
  switch: ["Switch AI", "ai"],
  voice: ["Voice", "main"],
  language: ["Language", "voice"],
  ask: ["Ask before", "main"],
  access: ["Access", "main"],
  shortcut: ["Shortcut", "main"],
  more: ["More", "main"],
  commands: ["What you can say", "more"],
  instructions: ["Instructions", "more"],
  updates: ["Updates", "more"],
  ...ownTitles,
};

let recording = false;
function stopRecording() {
  if (!recording) return;
  recording = false;
  window.removeEventListener("keydown", onShortcutKey, true);
}
// Electron's names for the keys. The physical key counts, so the shortcut
// stays the same on every keyboard layout.
// The name Flash answers to, at the start of a request.
function nameField() {
  const field = h("input.find", {
    "aria-label": tr("Name"),
    placeholder: "Flash",
    maxlength: 24,
    autocomplete: "off",
    spellcheck: "false",
    dir: "auto",
  });
  field.value = prefs.callName || "";
  const note = tip(
    tr("Start a request with it, like “{name}, open Safari”.", {
      name: prefs.callName || "Flash",
    }),
  );
  const save = quietly(async () => {
    await set("callName", field.value.trim());
    go("shortcut");
  });
  field.onkeydown = (event) => {
    if (event.key === "Enter") save();
  };
  return [
    h(".lab", null, tr("Name")),
    field,
    note,
    two(btn("pri", tr("Save"), save)),
  ];
}
function keyOf({ code }) {
  if (code === "Space") return "Space";
  if (/^Key[A-Z]$/.test(code)) return code.slice(3);
  if (/^Digit\d$/.test(code)) return code.slice(5);
  if (/^F\d{1,2}$/.test(code)) return code;
  return {
    ArrowUp: "Up",
    ArrowDown: "Down",
    ArrowLeft: "Left",
    ArrowRight: "Right",
    Enter: "Enter",
    Tab: "Tab",
  }[code];
}
async function onShortcutKey(event) {
  event.preventDefault();
  event.stopPropagation();
  if (event.code === "Escape") return cancelRecording();
  const key = keyOf(event);
  if (!key || event.repeat) return;
  const held = [
    event.metaKey && (prefs.platform === "darwin" ? "Command" : "Super"),
    event.ctrlKey && "Control",
    event.altKey && "Alt",
    event.shiftKey && "Shift",
  ].filter(Boolean);
  stopRecording();
  const result = await sky
    .invoke("shortcut", "change", [...held, key].join("+"))
    .catch(() => ({ error: "unsuitable" }));
  if (!result?.error) return go("shortcut");
  const owner =
    result.owner === "input"
      ? tr("switching keyboards")
      : result.owner === "system" || !result.owner
        ? ""
        : result.owner;
  draw1(
    "Shortcut",
    "shortcut",
    result.keys?.length ? caps(result.keys) : caps([]),
    tip(
      result.error === "unsuitable"
        ? tr("Hold Control, Option or Command and press another key with it.")
        : owner
          ? tr("{app} already uses this one. Pick another.", { app: owner })
          : tr("Another app already uses this one. Pick another."),
      "warn",
    ),
    two(
      btn(
        "sec",
        tr("Keep {keys}", { keys: prefs.shortcutKeys.join(" ") }),
        () => go("shortcut"),
      ),
      btn("pri", tr("Try again"), () => recordShortcut()),
    ),
  );
}
function cancelRecording() {
  stopRecording();
  sky.invoke("shortcut", "cancel");
  go("shortcut");
}
async function recordShortcut() {
  await sky.invoke("shortcut", "record");
  recording = true;
  const box = caps([], "rec");
  box.append(tr("Press the keys you want"));
  draw1(
    "Shortcut",
    "shortcut",
    box,
    tip(
      tr(
        prefs.platform === "darwin"
          ? "Tap fn, Control, Option or Command on its own, or hold one and press another key."
          : "Use Ctrl or Alt with another key.",
      ),
    ),
    two(btn("sec", tr("Cancel"), cancelRecording)),
  );
  window.addEventListener("keydown", onShortcutKey, true);
}

// Draw a page under its title. The main page keeps the bar on top instead.
function draw1(title, back, ...nodes) {
  const main = !title;
  panel.classList.toggle("paged", !main);
  $("settings").replaceChildren(
    ...(main
      ? []
      : [
          h(
            ".head",
            null,
            round("", tr("Back"), "back", () => go(back)),
            h(
              "span",
              { role: "heading", "aria-level": "1", tabindex: "-1" },
              tr(title),
            ),
            round("", tr("Close"), "close", closeSettings),
          ),
        ]),
    ...nodes.flat().filter(Boolean),
  );
}
const positions = new Map();
function go(next) {
  stopRecording();
  const settings = $("settings");
  const from = page;
  const [title, back] = titles[next] || [];
  if (back === from) positions.set(from, settings.scrollTop);
  page = next;
  draw1(title, back, pages[next]());
  const opener = settings.querySelector(`[data-page="${from}"]`);
  settings.scrollTop = opener ? (positions.get(next) ?? 0) : 0;
  refresh();
  if (opener) return opener.focus();
  // Start at the search field or the title, so Tab reaches the controls next.
  if (next !== "main")
    settings.querySelector("input.find, [role=heading]").focus();
}
function openSettings(next = "main") {
  if (prefs?.wayland) return;
  closeSheet();
  positions.clear();
  page = "";
  $("settings").hidden = false;
  keyboard(true);
  go(Object.hasOwn(pages, next) ? next : "main");
}
function closeSettings() {
  if (recording) sky.invoke("shortcut", "cancel");
  stopRecording();
  $("settings").hidden = true;
  $("settings").replaceChildren();
  panel.classList.remove("paged");
  page = "";
  refresh();
  input.focus();
  keyboard(false);
}
function settingsBack() {
  const back = titles[page]?.[1];
  if (back) go(back);
  else closeSettings();
}
// Draw the open page again when something changed, but keep the place, what
// is being typed and the focused control.
function applyPrefs(next) {
  // Every word on the page changes, so the page starts over in that language.
  if (prefs && prefs.locale !== next.locale) {
    sessionStorage.setItem("page", page);
    return location.reload();
  }
  prefs = next;
  input.lang = prefs.language === "auto" ? "" : prefs.language;
  refresh();
  if (
    !page ||
    recording ||
    ["instructions", "models", "language"].includes(page) ||
    Object.hasOwn(ownPages, page)
  )
    return;
  const top = $("settings").scrollTop;
  const list = () => [...$("settings").querySelectorAll("button, input")];
  const at = list().indexOf(document.activeElement);
  const [title, back] = titles[page] || [];
  draw1(title, back, pages[page]());
  $("settings").scrollTop = top;
  list()[at]?.focus({ preventScroll: true });
}

$("gear").onclick = () =>
  $("settings").hidden ? openSettings() : closeSettings();
// Clicking anywhere else closes Settings, in the bar or in another app. Not
// while that would lose something: text that isn't saved, keys being recorded
// or a permission people are turning on in the system's own settings.
function leaveSettings() {
  if ($("settings").hidden || recording) return;
  const area = $("settings").querySelector("textarea");
  if (area && area.value !== (area.dataset.saved ?? prefs.preferences)) return;
  if (page === "access" && accessRows().some((r) => r.off)) return;
  closeSettings();
}
window.addEventListener("blur", leaveSettings);
panel.addEventListener("pointerdown", ({ target }) => {
  if (!$("settings").contains(target) && !$("gear").contains(target))
    leaveSettings();
});
sky
  .invoke("settings")
  .then(async (saved) => {
    setPlatform(saved.platform);
    setUiLanguage(saved.locale);
    applyPrefs(saved);
    // A login launch stays quiet: no microphone, screen or ChatGPT process
    // until the bar is opened and the person asks.
    if (
      !saved.wayland &&
      !saved.startedAtLogin &&
      saved.onboarded &&
      !saved.autoListen &&
      saved.provider === "chatgpt"
    )
      sky.send("warm");
    settled = true;
    const reopen = sessionStorage.getItem("page");
    sessionStorage.removeItem("page");
    if (reopen) openSettings(reopen);
    offer();
    await listenOnOpen();
  })
  .catch(fail);
