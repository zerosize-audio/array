// The planes of the help page. The ranges and curves are those of src/dsp/spec.rs.
"use strict";

const clamp = (v, lo = 0, hi = 1) => Math.min(hi, Math.max(lo, v));
const unit = (v, u) => {
  switch (u) {
    case "Hz": return v >= 1000 ? `${(v / 1000).toFixed(2)} kHz` : `${v.toFixed(1)} Hz`;
    case "s": return v < 1 ? `${(v * 1000).toFixed(0)} ms` : `${v.toFixed(2)} s`;
    case "ms": return `${v.toFixed(v >= 100 ? 0 : 1)} ms`;
    case "%": return `${v.toFixed(0)} %`;
    default: return `${v.toFixed(1)} ${u}`;
  }
};
const lin = (lo, hi, u) => ({ v: n => lo + (hi - lo) * n, t(n) { return unit(this.v(n), u); } });
const exp = (lo, hi, u) => ({ v: n => lo * (hi / lo) ** n, t(n) { return unit(this.v(n), u); } });
const pow = (max, e, u) => ({ v: n => max * n ** e, t(n) { return unit(this.v(n), u); } });
const gain = (one, db) => ({
  v: n => (n / one) ** ((db / 20) * Math.LN10 / -Math.log(one)),
  t(n) {
    const v = this.v(n);
    if (v < 1e-4) return "-inf dB";
    const d = 20 * Math.log10(v);
    return `${d < -0.05 ? "" : "+"}${(Math.abs(d) < 0.05 ? 0 : d).toFixed(1)} dB`;
  },
});
const decay = {
  v: n => (n > 0.98 ? Infinity : 0.01 * 2000 ** (n / 0.98)),
  t(n) { const v = this.v(n); return v === Infinity ? "HOLD" : unit(v, "s"); },
};
const shift = {
  v: n => (n < 0.02 ? -Infinity : -48 + (96 * (n - 0.02)) / 0.98),
  t(n) { const v = this.v(n); return v === -Infinity ? "STALL" : `${v >= 0 ? "+" : ""}${v.toFixed(1)} st`; },
};
const percent = lin(0, 100, "%");

// The picture beside the plane is W wide and H high, with its base line at BASE.
const W = 400, H = 300, BASE = 268, TOP = 28, LEFT = 20, RIGHT = 380;
const across = t => LEFT + (RIGHT - LEFT) * t;
const path = pts => "M" + pts.map(([x, y]) => `${x.toFixed(1)} ${y.toFixed(1)}`).join("L");
const text = (x, y, s, anchor = "start") => `<text x="${x}" y="${y}" text-anchor="${anchor}">${s}</text>`;
const line = (x1, y1, x2, y2, c = "g") => `<path class="${c}" d="M${x1} ${y1}L${x2} ${y2}"/>`;
const octaves = hz => 12 * Math.log2(hz);

function hertz() {
  return [[100, "100 Hz"], [1000, "1 kHz"], [10000, "10 kHz"]].map(([f, name]) => {
    const x = across(Math.log10(f / 20) / 3);
    return line(x, TOP, x, BASE) + text(x, H - 14, name, "middle");
  }).join("");
}

const TOYS = {
  chisel: {
    at: [0.52, 0.64, 0.6, 0.5],
    axes: [["PITCH", exp(20, 20000, "Hz")], ["WIDTH", lin(-60, 60, "st")], ["GAIN", gain(0.6, 18)]],
    knob: ["SLOPE", exp(0.1, 36, "st")],
    name: "What passes",
    draw([hz, width, g, slope]) {
      const half = 2 ** (Math.abs(width) / 24);
      const low = hz <= 20.5 ? -1000 : octaves(hz / half);
      const high = hz <= 20.5 ? octaves(20 * 2 ** (Math.abs(width) / 6)) : octaves(hz * half);
      const amount = Math.min(Math.abs(width) / 0.5, 1);
      const edge = over => { const t = clamp(over / slope + 0.5); return t * t * (3 - 2 * t); };
      const pts = [];
      for (let i = 0; i <= 360; i++) {
        const p = octaves(20 * 1000 ** (i / 360));
        const s = edge(p - low) * edge(high - p) * amount;
        const level = width > 0 ? 1 - amount + s * g : 1 - s;
        pts.push([across(i / 360), BASE - 90 * level]);
      }
      for (const q of pts) q[1] = clamp(q[1], TOP, BASE);
      return hertz() + line(LEFT, BASE - 90, RIGHT, BASE - 90) + text(RIGHT, BASE - 96, "0 dB", "end")
        + `<path class="area" d="${path([[LEFT, BASE], ...pts, [RIGHT, BASE]])}Z"/><path class="wave" d="${path(pts)}"/>`;
    },
  },
  reson: {
    at: [0.62, 0.72, 0.7, 0.2],
    axes: [["PITCH", exp(2, 4000, "Hz")], ["DECAY", decay], ["GAIN", gain(0.7, 6)]],
    knob: ["DAMP", percent],
    name: "How long each overtone rings",
    draw([hz, seconds, g, damp]) {
      let out = hertz();
      for (let n = 1; n <= 60 && hz * n < 20000; n++) {
        if (hz * n < 20) continue;
        // A sketch: what DAMP takes grows with the pitch of the overtone.
        const loss = (damp / 100) ** 2 * ((hz * n) / 2500) ** 2 * 12;
        const t = 1 / (1 / seconds + loss);
        const h = clamp(Math.log(Math.max(t, 0.01) / 0.01) / Math.log(2000)) * (BASE - TOP);
        const x = across(Math.log10((hz * n) / 20) / 3);
        out += `<path class="${n === 1 ? "wave" : "thin"}" style="opacity:${clamp(g, 0.1, 1)}" d="M${x.toFixed(1)} ${BASE}V${(BASE - Math.max(h, 1)).toFixed(1)}"/>`;
      }
      return out + line(LEFT, BASE, RIGHT, BASE);
    },
  },
  loris: {
    at: [0.35, 0.06, 0.7, 0],
    axes: [["PITCH", exp(20, 20000, "Hz")], ["NOISE", percent], ["GAIN", gain(0.7, 6)]],
    knob: ["SHAPE", percent],
    name: "The wave of this cursor",
    draw(_, [x, noise, z, shape]) {
      const turns = 2 + Math.round(x * 10), mid = (TOP + BASE) / 2;
      const loud = clamp(gain(0.7, 6).v(z), 0, 1.6) * 62;
      const tri = Math.min(shape * 2, 1), pulse = Math.max(shape * 2 - 1, 0);
      const pts = [];
      let low = 0, seed = 7;
      for (let i = 0; i <= 720; i++) {
        const p = ((i / 720) * turns) % 1;
        const sine = Math.sin(2 * Math.PI * p);
        const t = 1 - 4 * Math.abs(((p + 0.25) % 1) - 0.5);
        let v = sine + (t - sine) * tri;
        v += ((i > 0 && p < turns / 720 ? 1 : 0) - v) * pulse;
        seed = (seed * 16807) % 2147483647;
        low += 0.12 * ((seed / 1073741823.5 - 1) - low);
        v *= Math.sqrt(1 - noise) + Math.sqrt(2 * noise) * low * 4;
        pts.push([across(i / 720), clamp(mid - v * loud, TOP, BASE)]);
      }
      return line(LEFT, mid, RIGHT, mid) + `<path class="wave" d="${path(pts)}"/>` + text(LEFT, H - 14, "not to scale");
    },
  },
  grain: {
    at: [0.36, 0.64, 0.7, 0.55],
    axes: [["DELAY", pow(10, 3, "s")], ["SHIFT", shift], ["GAIN", gain(0.7, 6)]],
    knob: ["WINDOW", exp(4, 2000, "ms")],
    name: "One sound, and its copy made of grains",
    draw(_, [x, y, z, window]) {
      const rate = 2 ** (clamp(shift.v(y), -48, 48) / 24), still = shift.v(y) === -Infinity;
      const size = 16 + window * 90, from = across(0.04 + x * 0.5), g = clamp(gain(0.7, 6).v(z), 0, 1.3);
      const upper = 98, lower = 206, pts = [];
      for (let i = 0; i <= 200; i++) pts.push([across(0.02) + i * 0.7, upper - 36 * Math.sin(i / 3.2) * Math.sin(Math.PI * i / 200)]);
      let out = line(LEFT, upper, RIGHT, upper) + line(LEFT, lower, RIGHT, lower)
        + text(LEFT, 48, "in") + text(LEFT, 158, "out") + `<path class="thin" d="${path(pts)}"/>`;
      for (let at = from, n = 0; at < RIGHT - 4 && n < 60; at += size / 2, n++) {
        const own = [], hill = [];
        for (let i = 0; i <= 40; i++) {
          const px = at + (size * i) / 40;
          if (px > RIGHT) break;
          const w = Math.sin((Math.PI * i) / 40) ** 2;
          hill.push([px, lower - 46 * w * g]);
          own.push([px, still ? lower - 30 * w * g : lower - 46 * g * w * Math.sin(((px - at) / 2.2) * rate + n)]);
        }
        if (own.length > 1) out += `<path class="thin" style="opacity:.6" d="${path(hill)}"/><path class="wave" d="${path(own)}"/>`;
      }
      return out + text(RIGHT, H - 14, "time", "end");
    },
  },
  tape: {
    at: [0.59, 0.6, 0.7, 0.5],
    axes: [["DELAY", exp(0.001, 30, "s")], ["CUTOFF", exp(40, 18000, "Hz")], ["GAIN", gain(0.7, 6)]],
    knob: ["FEEDBACK", lin(0, 110, "%")],
    name: "One click, and its echoes",
    draw([seconds, , g, fb]) {
      const span = [0.01, 0.1, 1, 4, 20, 60].find(s => s >= seconds * 1.6) || 60;
      let out = line(LEFT, BASE, RIGHT, BASE) + text(LEFT, H - 14, "0") + text(RIGHT, H - 14, unit(span, "s"), "end")
        + `<path class="thin" d="M${LEFT} ${BASE}V${TOP + 30}"/>`;
      let level = g;
      for (let n = 1; n < 400 && n * seconds <= span && level > 0.004; n++) {
        const x = across((n * seconds) / span);
        out += `<path class="wave" d="M${x.toFixed(1)} ${BASE}V${(BASE - clamp(level / 2) * 2 * 105).toFixed(1)}"/>`;
        // Taps together never feed back more than FEEDBACK says; above 100 % the tape saturates.
        level = Math.min(level * (fb / 100) * Math.min(g, 1), 1.3);
      }
      return out;
    },
  },
  "space-fold": {
    at: [0.14, 0.72, 0.8, 0.7],
    axes: [["DISTANCE", lin(0, 50, "m")], ["AZIMUTH", lin(-100, 100, "%")], ["DRIVE", gain(0.7, 6)]],
    knob: ["FOLD", percent],
    name: "Where it is, and what the folder makes of it",
    draw([metres, side, drive], [, , , fold]) {
      const cx = 200, cy = 164, r = (metres / 50) * 112, a = (side / 100) * Math.PI / 2;
      let out = [112, 75, 37].map(q => `<path class="g" d="M${cx - q} ${cy}A${q} ${q} 0 0 1 ${cx + q} ${cy}"/>`).join("");
      const x = cx + Math.sin(a) * r, y = cy - Math.cos(a) * r;
      out += line(cx - 112, cy, cx + 112, cy) + text(cx - 120, cy, "L", "end") + text(cx + 120, cy, "R")
        + text(cx + 4, cy - 116, "50 m") + `<path class="thin" d="M${cx} ${cy}L${x.toFixed(1)} ${y.toFixed(1)}"/>`
        + `<circle class="cursor" cx="${x.toFixed(1)}" cy="${y.toFixed(1)}" r="6"/>`
        + `<path class="thin" d="M${cx - 9} ${cy}a9 9 0 1 1 18 0a9 9 0 1 1 -18 0"/>`;
      const level = drive / (1 + metres * 0.2), pts = [], mid = 236;
      for (let i = 0; i <= 400; i++) {
        const v = Math.sin((i / 400) * 6 * Math.PI) * level;
        const f = Math.sin(v * (1 + 11 * fold * fold));
        pts.push([across(i / 400), mid - 34 * clamp(v + (f - v) * Math.min(fold * 10, 1), -1.5, 1.5)]);
      }
      return out + line(LEFT, mid, RIGHT, mid) + `<path class="wave" d="${path(pts)}"/>`;
    },
  },
};

function toy(root, spec) {
  const at = [...spec.at], names = [...spec.axes, spec.knob];
  const slider = k => `<label><span>${names[k][0]}</span><output></output><input type="range" min="0" max="1" step="0.005" value="${at[k]}" aria-label="${names[k][0]}"></label>`;
  let grid = "";
  for (let i = 1; i < 5; i++) grid += line(i * 80, 0, i * 80, H) + (i < 4 ? line(0, i * 75, W, i * 75) : "");
  root.innerHTML = `<div class="views"><div class="view"><svg class="plane" viewBox="0 0 ${W} ${H}" tabindex="0" role="application"
      aria-label="Plane: drag the cursor, or use the arrow keys">${grid}${text(14, 22, names[1][0])}${text(W - 14, H - 14, names[0][0], "end")}
      <circle class="halo"/><circle class="cursor" r="8"/></svg></div>
    <div class="view"><svg viewBox="0 0 ${W} ${H}" role="img" aria-label="${spec.name}">${text(LEFT, 18, spec.name)}<g></g></svg></div></div>
    <div class="read">${[0, 1, 2, 3].map(slider).join("")}</div>`;
  const plane = root.querySelector(".plane"), picture = root.querySelector("g");
  const [halo, dot] = plane.querySelectorAll("circle");
  const outputs = root.querySelectorAll("output"), inputs = root.querySelectorAll("input");
  const show = () => {
    const x = 8 + at[0] * (W - 16), y = H - 8 - at[1] * (H - 16);
    for (const c of [halo, dot]) { c.setAttribute("cx", x); c.setAttribute("cy", y); }
    halo.setAttribute("r", 8 + at[2] * 40);
    names.forEach(([, map], k) => {
      outputs[k].textContent = map.t(at[k]);
      inputs[k].value = at[k];
      inputs[k].setAttribute("aria-valuetext", map.t(at[k]));
    });
    picture.innerHTML = spec.draw(names.map(([, map], k) => map.v(at[k])), at);
  };
  const move = e => {
    const r = plane.getBoundingClientRect();
    at[0] = clamp((((e.clientX - r.left) / r.width) * W - 8) / (W - 16));
    at[1] = clamp(1 - (((e.clientY - r.top) / r.height) * H - 8) / (H - 16));
    show();
  };
  plane.addEventListener("pointerdown", e => { plane.setPointerCapture(e.pointerId); move(e); });
  plane.addEventListener("pointermove", e => { if (plane.hasPointerCapture(e.pointerId)) move(e); });
  plane.addEventListener("keydown", e => {
    const step = { ArrowLeft: [0, -1], ArrowRight: [0, 1], ArrowDown: [1, -1], ArrowUp: [1, 1] }[e.key];
    if (!step) return;
    e.preventDefault();
    at[step[0]] = clamp(at[step[0]] + step[1] * (e.shiftKey ? 0.005 : 0.02));
    show();
  });
  inputs.forEach((input, k) => input.addEventListener("input", () => { at[k] = +input.value; show(); }));
  show();
}
for (const root of document.querySelectorAll(".toy")) toy(root, TOYS[root.dataset.engine]);

// A number on the drawing and its line in the legend light up together.
for (const a of document.querySelectorAll(".front a")) {
  const own = document.querySelector(a.getAttribute("href"));
  for (const el of [a, own]) {
    el.addEventListener("pointerenter", () => [a, own].forEach(x => x.classList.add("hot")));
    el.addEventListener("pointerleave", () => [a, own].forEach(x => x.classList.remove("hot")));
  }
}

// Dark as the editor is, or light.
const looks = document.querySelectorAll(".look button");
const look = light => {
  document.documentElement.classList.toggle("light", light);
  looks.forEach(b => b.setAttribute("aria-pressed", String((b.dataset.look === "light") === light)));
};
looks.forEach(b => b.addEventListener("click", () => {
  look(b.dataset.look === "light");
  try { localStorage.setItem("look", b.dataset.look); } catch { /* not kept */ }
}));
look(document.documentElement.classList.contains("light"));

// The index follows the page.
const links = new Map([...document.querySelectorAll(".index a")].map(a => [a.getAttribute("href").slice(1), a]));
const parts = [...links.keys()].map(id => document.getElementById(id));
let here = null;
const follow = () => {
  const end = innerHeight + scrollY >= document.documentElement.scrollHeight - 4;
  const now = end ? parts.at(-1) : parts.findLast(p => p.getBoundingClientRect().top < 160);
  const a = now ? links.get(now.id) : null;
  if (a === here) return;
  here?.classList.remove("here");
  here = a;
  if (!a) return;
  a.classList.add("here");
  const list = a.parentElement;
  if (list.scrollWidth > list.clientWidth) list.scrollLeft = a.offsetLeft - 20;
};
addEventListener("scroll", follow, { passive: true });
follow();
