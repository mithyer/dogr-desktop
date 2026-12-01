// Manual measurement, not part of the build: what one render of the pi coding agent costs when the transcript is long.
//
// It drives pi's own terminal library (`TuiMainScreen`, `Text`, `Image` of @earendil-works/pi-tui) over a fake terminal,
// fills it with a transcript and times a render after a one-line change (a spinner tick). No model, no real terminal.
//
//   node tools/pi-render-cost.mjs <pictures> <text lines>        e.g. 661 2000
//   NOIMG=1 node tools/pi-render-cost.mjs 661 2000              the same with inline pictures switched off
//   PI_TUI_INDEX=<path to pi-tui/dist/index.js>                 where pi-tui is (default: the pi install of this user)
//
// Results of 2026-12-01 (see docs/design.md, "Lag with a long transcript"): 2000 lines 0.6 ms, 30000 lines 8.7 ms,
// 661 pictures (179 MB) 84 ms, the same with pictures off 1.0 ms per render.
import zlib from "node:zlib";
const base = process.env.PI_TUI_INDEX ?? `${process.env.HOME}/.pi/agent/install/releases/1.7.0/node_modules/@earendil-works/pi-tui/dist/index.js`;
const { TuiMainScreen, Text, Image, setCapabilities } = await import(base);
const images = Number(process.argv[2] ?? 0);
const textLines = Number(process.argv[3] ?? 2000);

function crc32(buf) {
  let c, crc = ~0;
  for (let n = 0; n < buf.length; n++) {
    c = (crc ^ buf[n]) & 0xff;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    crc = (crc >>> 8) ^ c;
  }
  return ~crc >>> 0;
}
// A noise picture (does not compress), like a screenshot's worth of data.
function png(w, h, salt) {
  const raw = Buffer.alloc((w * 3 + 1) * h);
  let seed = 7 + salt * 7919;
  for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) {
      const o = y * (w * 3 + 1) + 1 + x * 3;
      seed = (seed * 1664525 + 1013904223) >>> 0;
      raw[o] = seed >>> 24; raw[o + 1] = (seed >>> 16) & 255; raw[o + 2] = (seed >>> 8) & 255;
    }
  }
  const chunk = (t, d) => { const len = Buffer.alloc(4); len.writeUInt32BE(d.length); const td = Buffer.concat([Buffer.from(t), d]); const crc = Buffer.alloc(4); crc.writeUInt32BE(crc32(td)); return Buffer.concat([len, td, crc]); };
  const ihdr = Buffer.alloc(13); ihdr.writeUInt32BE(w, 0); ihdr.writeUInt32BE(h, 4); ihdr[8] = 8; ihdr[9] = 2;
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk("IHDR", ihdr), chunk("IDAT", zlib.deflateSync(raw, { level: 1 })), chunk("IEND", Buffer.alloc(0))]);
}

let written = 0;
const terminal = {
  start() {}, stop() {}, drainInput: async () => {}, write(d) { written += d.length; },
  get columns() { return 120; }, get rows() { return 50; }, get kittyProtocolActive() { return true; },
  moveBy() {}, hideCursor() {}, showCursor() {}, clearLine() {}, clearFromCursor() {}, clearScreen() {},
  setTitle() {}, setProgress() {}, setProgramStatus() {},
};
setCapabilities?.({ images: process.env.NOIMG ? null : "kitty", trueColor: true, hyperlinks: true });
const tui = new TuiMainScreen(terminal);
const theme = { fallbackColor: (s) => s };
const spinner = new Text("working...", 1, 0);
for (let i = 0; i < textLines; i++) tui.addChild(new Text(`message line ${i} ${"lorem ipsum ".repeat(6)}`, 1, 0));
const uniques = Array.from({ length: 12 }, (_, i) => png(260, 260, i).toString("base64"));
for (let i = 0; i < images; i++) {
  tui.addChild(new Image(uniques[i % uniques.length], "image/png", theme, { maxWidthCells: 60 }));
  tui.addChild(new Text(`after image ${i}`, 1, 0));
}
tui.addChild(spinner);
tui.start();
tui.renderNow(true); // first full draw
const payload = uniques[0].length;
const mb = (n) => (n / 1e6).toFixed(2);
let before = performance.now();
let bytes0 = written;
for (let i = 0; i < 20; i++) { spinner.setText(`working ${i}`); tui.renderNow(); }
const per = (performance.now() - before) / 20;
console.log(`images=${images} textLines=${textLines} (one picture = ${(payload / 1000).toFixed(0)} KB base64, ${(images * payload / 1e6).toFixed(0)} MB in all): one render after a spinner tick = ${per.toFixed(1)} ms, written per render ${mb((written - bytes0) / 20)} MB`);

// A streaming answer that is taller than the screen: its top row sits above the viewport, so pi may repaint everything
// (earendil-works/pi#9255). Reports how much it writes to the terminal per frame in that case.
const tall = new Text("", 1, 0);
tui.addChild(tall);
before = performance.now();
bytes0 = written;
for (let i = 0; i < 6; i++) {
  tall.setText(Array.from({ length: 80 + i }, (_, k) => `streaming line ${k} frame ${i}`).join("\n"));
  tui.renderNow();
}
console.log(`a streaming tail taller than the screen: ${((performance.now() - before) / 6).toFixed(1)} ms per frame, written per frame ${mb((written - bytes0) / 6)} MB`);
process.exit(0);
