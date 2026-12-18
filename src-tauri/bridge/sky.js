// The bridge between a Flash window and the Rust side. Replaces Electron's
// app/preload.js and app/setup-preload.js: each window gets `window.sky` with
// the same names, and Rust checks every call against that window's own list.
(() => {
  const role = "__ROLE__";
  const tauri = () => window.__TAURI__;
  const current = () => tauri().webviewWindow.getCurrentWebviewWindow();
  // Rust answers a refusal with its message. The pages expect an Error.
  const call = (kind, name, args) =>
    tauri()
      .core.invoke("sky", { kind, name, args })
      .catch((error) => {
        throw new Error(
          typeof error === "string" ? error : "Something went wrong.",
        );
      });
  const listen = (event, fn) =>
    current().listen(event, ({ payload }) =>
      fn(...(Array.isArray(payload) ? payload : [payload])),
    );
  const sky = {
    on:
      role === "setup"
        ? (fn) => listen("setup", fn)
        : (name, fn) => {
            if (["ui", "mark", "clear"].includes(name)) listen(name, fn);
          },
    send: (name, ...args) => {
      // Audio blocks arrive as raw bytes, which JSON can't carry.
      const plain = args.map((a) =>
        Object.prototype.toString.call(a) === "[object ArrayBuffer]"
          ? Array.from(new Uint8Array(a))
          : a,
      );
      call("send", name, plain).catch(() => {});
    },
    invoke: (name, ...args) => call("invoke", name, args),
  };
  Object.defineProperty(window, "sky", {
    value: Object.freeze(sky),
    writable: false,
    configurable: false,
  });
})();
