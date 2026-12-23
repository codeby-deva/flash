// Pages that only the Rust build has: what Flash did, what the AI saw, what
// stays private, notes for apps, and tasks people show once.
let openTask, picking, noteFor;
const later = (load, show) => {
  const box = h("div", null, tip(tr("Looking…")));
  load().then(
    (data) => box.replaceChildren(...[show(data)].flat(2).filter(Boolean)),
    (error) => box.replaceChildren(tip(tr(reason(error)), "warn")),
  );
  return box;
};
const when = (seconds) =>
  new Date(seconds * 1000).toLocaleString(uiLanguage, {
    dateStyle: "medium",
    timeStyle: "short",
  });
const number = (value, options) => value.toLocaleString(uiLanguage, options);
// What's deleted can't come back, so one press isn't enough.
const sure = (button) => {
  if (button.dataset.sure) return true;
  button.dataset.sure = "yes";
  button.textContent = tr("Press again to delete");
  return false;
};
const small = (label, act) =>
  h("button.btn.sec.sm", { onclick: quietly(act) }, label);
const ends = {
  done: "Done",
  answered: "Answered",
  paused: "Paused",
  stopped: "Stopped",
  failed: "Didn’t work",
};
const proofs = {
  checked: ["Checked", "ok"],
  changed: ["Changed", "ok"],
  unsure: ["Not sure", "no"],
  shown: ["Only shown", "go"],
};
function didWhat({ action, what, typed }) {
  if (action === "type")
    return tr("Typed {count} characters", { count: typed });
  if (action === "press") return tr("Pressed {keys}", { keys: what });
  if (action === "open")
    return tr("Opened {name}", {
      name: what
        .replace("https://", "")
        .replace(/^./, (letter) => letter.toUpperCase()),
    });
  if (action === "scroll") return tr("Scrolled");
  if (action === "copy_region") return tr("Took a screenshot");
  if (action === "move") return tr("Moved the pointer");
  return what ? tr("Clicked “{name}”", { name: what }) : tr("Clicked");
}

function ownMain() {
  if (!prefs.own) return [];
  const hidden = prefs.privateApps.length;
  return [
    section(
      "history",
      tr("History"),
      tr(prefs.history ? "What Flash did and what your AI saw" : "Off"),
    ),
    section(
      "privacy",
      tr("Privacy"),
      prefs.onlyApp
        ? tr("Your AI sees one app")
        : hidden
          ? tr("Hidden apps: {count}", { count: hidden })
          : tr("Passwords are covered"),
    ),
  ];
}
function ownMore() {
  if (!prefs.own) return [];
  return [
    section(
      "teach",
      tr("Show it once"),
      tr("Do a task, and Flash can repeat it"),
    ),
    section(
      "notes",
      tr("Notes for apps"),
      tr("What your AI should know there"),
    ),
    row(
      tr("App language"),
      "",
      segments(
        tr("App language"),
        [
          ["auto", tr("Automatic")],
          ["en", "English"],
          ["es", "Español"],
        ],
        prefs.uiLanguage,
        attempt((value) => set("uiLanguage", value)),
      ),
    ),
    toggles(
      tr("Work in the background"),
      tr("You use another app, and Flash goes on in the first one"),
      prefs.background,
      attempt((on) => set("background", on)),
    ),
    toggles(
      tr("Practice mode"),
      tr("Flash shows what it would do and clicks nothing"),
      prefs.practice,
      attempt((on) => set("practice", on)),
    ),
    opens(
      tr("Copy a report"),
      tr("For help with a problem. Nothing private is in it."),
      quietly(async () => {
        await sky.invoke("report");
        $("settings").append(tip(tr("Copied. Paste it where you ask."), "ok"));
        $("settings").scrollTop = $("settings").scrollHeight;
      }),
    ),
  ];
}
// Only while a ChatGPT conversation is open can Flash ask how full the plan is.
function planRow() {
  return later(
    () => sky.invoke("plan"),
    (plan) =>
      plan?.now &&
      row(
        tr("Plan used"),
        plan.week
          ? tr("{count}% this week", { count: Math.round(plan.week.used) })
          : "",
        tr("{count}% now", { count: Math.round(plan.now.used) }),
      ),
  );
}

const ownTitles = {
  history: ["History", "main"],
  task: ["Task", "history"],
  seen: ["What your AI saw", "history"],
  privacy: ["Privacy", "main"],
  apps: ["Choose an app", "privacy"],
  notes: ["Notes for apps", "more"],
  note: ["Notes for apps", "notes"],
  teach: ["Show it once", "more"],
};

const ownPages = {
  history() {
    const list = (data) => [
      data.waiting &&
        row(
          data.waiting.request,
          tr("Waiting in {app}", { app: data.waiting.app }),
          small(tr("Stop"), async () => {
            await sky.invoke("stopWaiting");
            go("history");
          }),
          "go",
        ),
      data.seen &&
        section(
          "seen",
          tr("What your AI saw"),
          tr("The last picture, as it was sent"),
        ),
      h(".lab", null, tr("Tasks")),
      !data.tasks.length && tip(tr("Nothing yet.")),
      data.tasks.slice(0, 60).map((task) =>
        opens(
          task.request,
          when(task.at),
          () => {
            openTask = task.at;
            go("task");
          },
          { value: tr(ends[task.end]), warn: task.end === "failed" },
        ),
      ),
      (data.tasks.length > 0 || data.seen) &&
        two(
          btn(
            "sec",
            tr("Delete all"),
            quietly(async ({ currentTarget: button }) => {
              if (!sure(button)) return;
              await sky.invoke("clearHistory");
              go("history");
            }),
          ),
        ),
    ];
    return [
      toggles(
        tr("Keep a history"),
        tr("On {computer} only. Never what you typed.", { computer: here() }),
        prefs.history,
        attempt((on) => set("history", on)),
      ),
      later(() => sky.invoke("history"), list),
    ];
  },
  task() {
    const run = (name) =>
      quietly(async () => {
        await sky.invoke(name, openTask);
        closeSettings();
      });
    return later(
      () => sky.invoke("task", openTask),
      (task) => {
        const { read, wrote, cost } = task.usage;
        return [
          h("b.sh", { dir: "auto" }, task.request),
          tip(
            when(task.at) +
              " · " +
              tr("Took {count} s", {
                count: number(task.took / 1000, { maximumFractionDigits: 1 }),
              }),
          ),
          !task.steps.length && tip(tr("Flash did nothing on the screen.")),
          task.steps.map((step) => {
            const [label, status] = proofs[step.proof];
            const place = step.action === "type" ? step.what : "";
            return row(
              didWhat(step),
              [place, step.app].filter(Boolean).join(" · "),
              tr(label),
              status,
            );
          }),
          task.ai &&
            tip(
              tr("{service} got {count} pictures.", {
                service: task.ai,
                count: task.pictures,
              }) +
                (read || wrote
                  ? " " +
                    tr("Tokens used: {count}.", { count: number(read + wrote) })
                  : "") +
                (cost == null
                  ? ""
                  : " " +
                    tr("It cost {price}.", {
                      price: number(cost, {
                        style: "currency",
                        currency: "USD",
                        maximumFractionDigits: 4,
                      }),
                    })),
            ),
          two(
            ...[
              task.undo && btn("sec", tr("Undo"), run("undo")),
              btn("pri", tr("Do it again"), run("again")),
            ].filter(Boolean),
          ),
        ];
      },
    );
  },
  seen() {
    return later(
      () => sky.invoke("seen"),
      ({ picture, to, at, covered }) => [
        h("img.shot", { src: picture, alt: tr("The picture your AI got") }),
        tip(
          tr("Sent to {service}, {time}. Flash forgets it when it closes.", {
            service: to,
            time: when(at),
          }),
        ),
        covered.length > 0 &&
          tip(
            tr("Private places covered first: {count}.", {
              count: covered.length,
            }),
            "ok",
          ),
      ],
    );
  },
  privacy() {
    const change = (list) => set("privateApps", list);
    return [
      tip(
        tr(
          "Passwords, card numbers and codes are covered in every picture. Flash can miss one, so close what must stay private.",
        ),
      ),
      toggles(
        tr("Show only one app"),
        tr("Your AI sees just the app you ask about"),
        prefs.onlyApp,
        attempt((on) => set("onlyApp", on)),
      ),
      h(".lab", null, tr("Apps your AI never sees")),
      !prefs.privateApps.length && tip(tr("None yet.")),
      ...prefs.privateApps.map((app) =>
        row(
          app.name,
          "",
          small(tr("Remove"), async () => {
            await change(prefs.privateApps.filter((a) => a.id !== app.id));
            go("privacy");
          }),
        ),
      ),
      two(
        btn("sec", tr("Add an app"), () => {
          picking = {
            back: "privacy",
            skip: prefs.privateApps.map((a) => a.id),
            pick: async ({ id, name }) => {
              await change([...prefs.privateApps, { id, name }]);
              go("privacy");
            },
          };
          go("apps");
        }),
      ),
    ];
  },
  apps() {
    titles.apps[1] = picking?.back || "privacy";
    return later(
      () => sky.invoke("apps"),
      (apps) => {
        const list = apps.filter((a) => !picking?.skip.includes(a.id));
        return [
          tip(tr("Apps that are open now.")),
          list.map((app) =>
            opens(
              app.name,
              "",
              quietly(() => picking.pick(app)),
            ),
          ),
          !list.length && tip(tr("Open the app first, then come back.")),
        ];
      },
    );
  },
  notes() {
    const edit = (app) => {
      noteFor = app;
      go("note");
    };
    const list = Object.entries(prefs.appNotes);
    return [
      tip(
        tr(
          "Sent to {service} only when you ask for something in that app. Don’t put passwords here.",
          { service: tr(serviceName(prefs.provider)) },
        ),
      ),
      ...list.map(([id, { name, text }]) =>
        opens(name, text.slice(0, 60), () => edit({ id, name })),
      ),
      two(
        btn("sec", tr("Add an app"), () => {
          picking = {
            back: "notes",
            skip: list.map(([id]) => id),
            pick: async (app) => edit(app),
          };
          go("apps");
        }),
      ),
    ];
  },
  note() {
    const area = h("textarea.area", {
      "aria-label": noteFor.name,
      placeholder: tr("For example: never use Reply All."),
      maxlength: 500,
      dir: "auto",
    });
    area.value = area.dataset.saved = prefs.appNotes[noteFor.id]?.text || "";
    return [
      h(".lab", null, noteFor.name),
      area,
      two(
        btn(
          "pri",
          tr("Save"),
          quietly(async () => {
            const { [noteFor.id]: _, ...next } = prefs.appNotes;
            const text = area.value.trim();
            if (text) next[noteFor.id] = { name: noteFor.name, text };
            await set("appNotes", next);
            go("notes");
          }),
        ),
      ),
    ];
  },
  teach() {
    const field = h("input.find", {
      "aria-label": tr("Name"),
      placeholder: tr("For example: Morning report"),
      maxlength: 60,
      autocomplete: "off",
      spellcheck: "false",
      dir: "auto",
    });
    const start = quietly(async () => {
      await sky.invoke("teach", field.value.trim());
      closeSettings();
      show("working", tr("Watching. Press Stop when you’re done."));
    });
    field.onkeydown = (event) => {
      if (event.key === "Enter") start();
    };
    return [
      tip(
        tr(
          "Do a task yourself, and Flash can repeat it without your AI. It keeps button names and what you type on {computer}, never passwords.",
          { computer: here() },
        ),
      ),
      later(
        () => sky.invoke("flows"),
        (flows) =>
          flows.map(({ name, steps, apps }) =>
            row(
              name,
              tr("Steps: {count} · {apps}", { count: steps, apps }),
              small(tr("Delete"), async ({ currentTarget: button }) => {
                if (!sure(button)) return;
                await sky.invoke("forgetFlow", name);
                go("teach");
              }),
            ),
          ),
      ),
      h(".lab", null, tr("New task")),
      field,
      tip(tr("Say or type its name later to run it.")),
      two(btn("pri", tr("Start"), start)),
    ];
  },
};
