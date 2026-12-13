// Drives the installed Tantou through WebView2's DevTools port.
// node cdp.mjs <port> targets
// node cdp.mjs <port> tap "<css selector>" [text]   (clicks the first visible match)
// node cdp.mjs <port> eval "<js>"            (awaits promises, prints JSON)
// node cdp.mjs <port> shot <out.png>
// node cdp.mjs <port> click <x> <y> [right]
// node cdp.mjs <port> key <Key> [ctrl|shift|alt combos joined by +]
// node cdp.mjs <port> type "<text>"
// node cdp.mjs <port> drag <x1> <y1> <x2> <y2>
// Optional env TARGET=<substring of page title> to pick a window.
import { writeFileSync } from "node:fs";

const [port, cmd, ...args] = process.argv.slice(2);
const list = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
const pages = list.filter((t) => t.type === "page");
if (cmd === "targets") {
  console.log(JSON.stringify(pages.map((p) => ({ title: p.title, url: p.url })), null, 1));
  process.exit(0);
}
const want = process.env.TARGET;
const page = want ? pages.find((p) => p.title.includes(want)) : pages[0];
if (!page) throw new Error("no page target");
const ws = new WebSocket(page.webSocketDebuggerUrl);
await new Promise((ok, fail) => { ws.onopen = ok; ws.onerror = fail; });
let seq = 0;
const waiting = new Map();
ws.onmessage = (e) => {
  const msg = JSON.parse(e.data);
  if (msg.id && waiting.has(msg.id)) {
    const { ok, fail } = waiting.get(msg.id);
    waiting.delete(msg.id);
    msg.error ? fail(new Error(JSON.stringify(msg.error))) : ok(msg.result);
  }
};
const send = (method, params = {}) =>
  new Promise((ok, fail) => {
    const id = ++seq;
    waiting.set(id, { ok, fail });
    ws.send(JSON.stringify({ id, method, params }));
  });

const MODS = { alt: 1, ctrl: 2, meta: 4, shift: 8 };
const KEYS = {
  Escape: 27, Enter: 13, Delete: 46, Backspace: 8, Tab: 9, Home: 36, End: 35,
  ArrowLeft: 37, ArrowUp: 38, ArrowRight: 39, ArrowDown: 40, F11: 122,
};

async function mouse(x, y, button = "left") {
  await send("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
  await send("Input.dispatchMouseEvent", { type: "mousePressed", x, y, button, clickCount: 1, buttons: button === "left" ? 1 : 2 });
  await send("Input.dispatchMouseEvent", { type: "mouseReleased", x, y, button, clickCount: 1 });
}

try {
  if (cmd === "eval") {
    const r = await send("Runtime.evaluate", { expression: args[0], awaitPromise: true, returnByValue: true });
    if (r.exceptionDetails) console.log("EXCEPTION", JSON.stringify(r.exceptionDetails.exception?.description ?? r.exceptionDetails));
    else console.log(JSON.stringify(r.result.value, null, 1));
  } else if (cmd === "shot") {
    const r = await send("Page.captureScreenshot", { format: "png" });
    writeFileSync(args[0], Buffer.from(r.data, "base64"));
    console.log("saved", args[0]);
  } else if (cmd === "tap") {
    // node cdp.mjs <port> tap "<css selector>" [text contained]: clicks the centre of the first match.
    const [selector, text] = args;
    const expr = `(() => { const els = [...document.querySelectorAll(${JSON.stringify(selector)})].filter(e => e.getClientRects().length && (${JSON.stringify(text ?? "")} === "" || (e.textContent + " " + (e.getAttribute("aria-label") ?? "")).includes(${JSON.stringify(text ?? "")}))); const el = els[0]; if (!el) return null; el.scrollIntoView({ block: "nearest" }); const r = el.getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height / 2 }; })()`;
    const r = await send("Runtime.evaluate", { expression: expr, returnByValue: true });
    const at = r.result.value;
    if (!at) throw new Error(`nothing visible matches ${selector} ${text ?? ""}`);
    await mouse(at.x, at.y);
    console.log("tapped", selector, text ?? "", Math.round(at.x), Math.round(at.y));
  } else if (cmd === "raw") {
    // node cdp.mjs <port> raw <Domain.method> '<json params>'
    console.log(JSON.stringify(await send(args[0], JSON.parse(args[1] ?? "{}"))));
  } else if (cmd === "hover") {
    await send("Input.dispatchMouseEvent", { type: "mouseMoved", x: Number(args[0]), y: Number(args[1]) });
    console.log("hovered");
  } else if (cmd === "wheel") {
    // node cdp.mjs <port> wheel x y deltaY [ctrl]: a real wheel tick, as from a mouse or touchpad.
    const [x, y, dy] = args.map(Number);
    await send("Input.dispatchMouseEvent", { type: "mouseWheel", x, y, deltaX: 0, deltaY: dy, modifiers: args[3] === "ctrl" ? MODS.ctrl : 0 });
    console.log("wheeled");
  } else if (cmd === "click") {
    await mouse(Number(args[0]), Number(args[1]), args[2] === "right" ? "right" : "left");
    console.log("clicked");
  } else if (cmd === "drag") {
    const [x1, y1, x2, y2] = args.map(Number);
    await send("Input.dispatchMouseEvent", { type: "mouseMoved", x: x1, y: y1 });
    await send("Input.dispatchMouseEvent", { type: "mousePressed", x: x1, y: y1, button: "left", clickCount: 1, buttons: 1 });
    for (let i = 1; i <= 8; i++) {
      await send("Input.dispatchMouseEvent", { type: "mouseMoved", x: x1 + ((x2 - x1) * i) / 8, y: y1 + ((y2 - y1) * i) / 8, button: "left", buttons: 1 });
    }
    await send("Input.dispatchMouseEvent", { type: "mouseReleased", x: x2, y: y2, button: "left", clickCount: 1 });
    console.log("dragged");
  } else if (cmd === "stroke") {
    // node cdp.mjs <port> stroke x1 y1 x2 y2 ... : press at the first point, move through the rest.
    const pts = args.map(Number);
    await send("Input.dispatchMouseEvent", { type: "mouseMoved", x: pts[0], y: pts[1] });
    await send("Input.dispatchMouseEvent", { type: "mousePressed", x: pts[0], y: pts[1], button: "left", clickCount: 1, buttons: 1 });
    for (let i = 2; i + 1 < pts.length; i += 2) {
      await send("Input.dispatchMouseEvent", { type: "mouseMoved", x: pts[i], y: pts[i + 1], button: "left", buttons: 1 });
    }
    const n = pts.length;
    await send("Input.dispatchMouseEvent", { type: "mouseReleased", x: pts[n - 2], y: pts[n - 1], button: "left", clickCount: 1 });
    console.log("stroked", pts.length / 2, "points");
  } else if (cmd === "key") {
    const key = args[0];
    const modifiers = (args[1] ?? "").split("+").filter(Boolean).reduce((m, k) => m | MODS[k], 0);
    const single = key.length === 1;
    const code = single ? key.toUpperCase().charCodeAt(0) : KEYS[key];
    const base = { key, code: single ? `Key${key.toUpperCase()}` : key, windowsVirtualKeyCode: code, modifiers };
    // Enter needs a char event too, or forms never submit.
    const text = key === "Enter" ? { text: "\r", unmodifiedText: "\r" } : {};
    await send("Input.dispatchKeyEvent", { type: key === "Enter" ? "keyDown" : "rawKeyDown", ...base, ...text });
    await send("Input.dispatchKeyEvent", { type: "keyUp", ...base });
    console.log("key", key, modifiers);
  } else if (cmd === "wheel") {
    // node cdp.mjs <port> wheel <x> <y> <deltaY> [ctrl]
    const [x, y, deltaY] = args.slice(0, 3).map(Number);
    await send("Input.dispatchMouseEvent", { type: "mouseWheel", x, y, deltaX: 0, deltaY, modifiers: args[3] === "ctrl" ? 2 : 0 });
    console.log("wheel", deltaY);
  } else if (cmd === "type") {
    await send("Input.insertText", { text: args[0] });
    console.log("typed");
  } else {
    throw new Error(`unknown command ${cmd}`);
  }
} finally {
  ws.close();
}
