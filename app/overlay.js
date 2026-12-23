// Corner shapes follow the system, as in Flash's other windows.
if (!/Mac/.test(navigator.platform))
  document.documentElement.classList.add("win");
const place = (el, left, top, width, height) =>
  Object.assign(el.style, {
    left: left + "px",
    top: top + "px",
    width: width + "px",
    height: height + "px",
  });
function add(action) {
  const el = document.createElement("div");
  el.className = "mark " + action;
  document.body.append(el);
  return el;
}
// A box stands a little outside its target, but never off the screen.
function drawBox(el, x, y, w, h) {
  const edge = 4;
  const left = Math.max(edge, x - 10);
  const top = Math.max(edge, y - 10);
  const right = Math.min(innerWidth - edge, x + w + 10);
  const bottom = Math.min(innerHeight - edge, y + h + 10);
  place(el, left, top, Math.max(0, right - left), Math.max(0, bottom - top));
}
function drawLine(el, x, y, w, h) {
  place(el, x, y, w, h);
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("width", "100%");
  svg.setAttribute("height", "100%");
  svg.innerHTML = '<line x2="100%" y2="100%"/>';
  el.append(svg);
}
// Flash's own pointer. The tip is the exact place. It glides there from where
// it is now, in a slight curve like a hand, and arrives exactly when Flash is
// ready to press. `around` is the button it's going for.
let peak;
let target;
const still = matchMedia("(prefers-reduced-motion: reduce)");
function whereNow() {
  const at = new DOMMatrix(getComputedStyle(peak).transform);
  return { x: at.e, y: at.f };
}
function path(from, to) {
  const dx = to.x - from.x;
  const dy = to.y - from.y;
  const far = Math.hypot(dx, dy);
  // Bends to the side by a little, and never on short ways.
  const bend = far < 60 ? 0 : Math.min(36, far * 0.07) * (dx < 0 ? 1 : -1);
  const side = { x: (-dy / (far || 1)) * bend, y: (dx / (far || 1)) * bend };
  return Array.from({ length: 13 }, (_, i) => {
    const t = i / 12;
    const out = Math.sin(Math.PI * t);
    return {
      transform: `translate(${from.x + dx * t + side.x * out}px, ${from.y + dy * t + side.y * out}px)`,
    };
  });
}
function markTarget(around, ms) {
  target?.remove();
  target = undefined;
  if (!around) return;
  const x = (around.x * innerWidth) / 1000;
  const y = (around.y * innerHeight) / 1000;
  const w = (around.w * innerWidth) / 1000;
  const h = (around.h * innerHeight) / 1000;
  target = add("target");
  target.style.animationDuration = Math.max(ms, 160) + "ms";
  place(target, x - 5, y - 5, w + 10, h + 10);
}
function movePointer({ x, y, slow, ms = slow ? 700 : 200, around }) {
  const to = { x: (x * innerWidth) / 1000, y: (y * innerHeight) / 1000 };
  let from;
  if (peak?.isConnected) from = whereNow();
  else {
    peak = document.createElement("div");
    peak.innerHTML =
      '<svg viewBox="0 0 34 34"><path d="M6 5 28 13.5 18 18 13.5 28Z"/></svg>';
    peak.className = "pointer";
    document.body.append(peak);
    // The first time, it comes up from a little below.
    from = { x: to.x + 40, y: to.y + 60 };
  }
  markTarget(around, ms);
  for (const old of peak.getAnimations()) old.cancel();
  peak.style.transform = `translate(${to.x}px, ${to.y}px)`;
  if (!still.matches)
    peak.animate(path(from, to), {
      duration: ms,
      easing: "cubic-bezier(0.3, 0, 0.1, 1)",
    });
}
function tapPointer() {
  if (!peak) return;
  peak.classList.remove("tap");
  void peak.offsetWidth;
  peak.classList.add("tap");
  target?.classList.add("pressed");
}
sky.on("clear", () => document.body.replaceChildren());
sky.on("mark", (s) => {
  if (s.action === "pointer") return movePointer(s);
  if (s.action === "tap") return tapPointer();
  if (s.action === "numbers") {
    document.body.replaceChildren();
    for (const [i, { x, y }] of s.points.entries()) {
      const badge = add("number");
      badge.style.left = x + "px";
      badge.style.top = y + "px";
      badge.textContent = String(i + 1);
    }
    return;
  }
  const el = add(s.action);
  const x = (s.x * innerWidth) / 1000;
  const y = (s.y * innerHeight) / 1000;
  if (s.action === "label") {
    place(el, x, y, 0, 0);
    return placeLabel(el, s);
  }
  const w = ((s.w || 0) * innerWidth) / 1000;
  const h = ((s.h || 0) * innerHeight) / 1000;
  if (s.action === "line") drawLine(el, x, y, w, h);
  else drawBox(el, x, y, w, h);
  if (s.text) placeCaption(el, s.text);
});
