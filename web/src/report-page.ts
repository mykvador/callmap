import { h } from "./dom.ts";
import { lexLine } from "./clex.ts";
import type { Stop } from "./export-path.ts";

const style = `
:root { color-scheme:dark; --mint:#71dcd1; --gold:#f7bd6a; --rule:#303845; --dim:#a3afc0;
  --mono:ui-monospace,"SFMono-Regular",Consolas,monospace }
* { box-sizing:border-box }
body { margin:0; background:#12171f; color:#e9edf4; font:15px/1.5 system-ui,sans-serif }
header,main,footer { width:min(1180px,94%); margin:auto }
header,footer,.controls,.location { display:flex; align-items:center; gap:12px; flex-wrap:wrap }
header { min-height:76px; border-bottom:1px solid var(--rule); padding:12px 0 }
header b { font-size:21px; letter-spacing:-.7px; color:var(--mint) }
header span { font-size:13px; color:var(--dim); padding-left:14px; border-left:1px solid var(--rule) }
main { padding:clamp(16px,4vw,48px) 0 24px }
h1,h2,p { margin:0; overflow-wrap:anywhere }
h1 { font:600 clamp(18px,2.35vw,29px)/1.4 var(--mono); letter-spacing:-.4px }
p { margin-top:10px; color:var(--dim) }
.grid { display:grid; grid-template-columns:minmax(230px,31%) minmax(0,1fr); gap:clamp(13px,3vw,40px); margin-top:28px }
nav { max-height:66vh; overflow:auto; scrollbar-width:thin; padding:3px }
a { text-decoration:none; color:inherit; display:flex; align-items:center; gap:12px; padding:12px; border:1px solid transparent;
  border-radius:10px; overflow-wrap:anywhere; --tone:var(--mint) }
a:hover,button:hover:enabled { background:#26303d }
a.proof { --tone:var(--gold) }
@media(min-width:761px) {
  nav a { position:relative }
  nav a:not(:last-child)::after { content:""; position:absolute; left:25px; top:calc(50% + 17px);
    border-left:1px solid #435065; height:calc(50% - 17px) }
  nav a:not(:first-child)::before { content:""; position:absolute; left:25px; bottom:calc(50% + 17px);
    border-left:1px solid #435065; height:calc(50% - 17px) }
  nav a.proof::before,nav a.proof::after { border-color:var(--gold); border-left-style:dashed }
}
a[aria-current] { border-color:var(--tone); background:#1e2a33 }
a i { font:500 13px var(--mono); color:var(--tone); border:1px solid; width:27px; height:27px; border-radius:50%;
  display:grid; place-items:center; flex:none }
a[aria-current] i { color:#10171e; background:var(--tone); border-color:var(--tone) }
a strong { font:500 14px/1.5 var(--mono) }
small { display:block; color:var(--dim); font-size:12px; margin-top:3px }
article { --tone:var(--mint); background:#1a202a; border:1px solid var(--rule); border-radius:14px; overflow:hidden; margin-bottom:14px }
article.proof { --tone:var(--gold) }
section { padding:20px }
section b { font:600 11px system-ui; color:var(--tone); letter-spacing:1.25px; text-transform:uppercase }
h2 { margin-top:8px; font:600 20px/1.45 var(--mono) }
section p { margin-top:6px; color:#c8d2df; font:14px/1.5 var(--mono) }
.location { border-top:1px solid var(--rule); padding:12px 20px; font:13px var(--mono); color:var(--tone); overflow-wrap:anywhere }
pre { margin:0; background:#10151d; padding:14px 0; overflow:auto; tab-size:4; font:14px/1.68 var(--mono) }
code { display:block; width:max-content; min-width:100%; font:inherit; padding:0 18px 0 0 }
code i { display:inline-block; min-width:6ch; margin:0 18px 0 10px; color:#8393a8; text-align:right; user-select:none; font:inherit }
.at { border-left:3px solid var(--tone); background:#253b41 }
.proof .at { background:#3d3126 }
.at i { color:var(--tone); margin-left:7px }
.t1 { color:#93a7b9 } .t2 { color:#a5d891 } .t3 { color:#e9bd88 } .t4 { color:#9fc6ff } .t5 { color:#ceaff1 }
.controls { margin-left:auto; gap:7px }
button { background:transparent; color:inherit; border:1px solid #425063; border-radius:8px; padding:8px 14px;
  font:500 14px system-ui; cursor:pointer }
button:disabled { opacity:.45; cursor:default }
#play { color:var(--mint); min-width:86px }
#position { min-width:6ch; font:13px var(--mono); text-align:right; color:var(--dim) }
footer { border-top:1px solid var(--rule); color:var(--dim); font-size:13px; padding:16px 0 }
@media(prefers-reduced-motion:no-preference) {
  article { animation:appear .17s ease-out }
  @keyframes appear { from { opacity:.6; transform:translateY(4px) } }
}
@media(max-width:760px) {
  .grid { display:flex; flex-direction:column; margin-top:15px }
  nav { display:flex; overflow:auto; max-height:none }
  nav a { padding:8px 10px; flex:none; max-width:245px }
  .controls { width:100%; margin:0 }
  #position { margin-left:auto }
  section { padding:15px }
  pre { font-size:13px }
  code i { margin-right:10px; min-width:4ch }
}
@media print {
  body { background:white; color:black }
  .controls,nav,footer { display:none }
  .grid,article[hidden] { display:block }
  article,pre { background:white; break-inside:avoid }
  pre { white-space:pre-wrap; overflow-wrap:anywhere }
  code { width:100% }
  body * { color:black!important }
}`;

function reader() {
  const buttons = document.querySelectorAll("nav a");
  const cards = document.querySelectorAll("article");
  const back = document.querySelector<HTMLButtonElement>("#back")!;
  const next = document.querySelector<HTMLButtonElement>("#next")!;
  const play = document.querySelector<HTMLButtonElement>("#play")!;
  const position = document.querySelector("#position")!;
  let active = 0;
  let timer: number | undefined;
  function pause() {
    window.clearInterval(timer);
    timer = undefined;
    play.textContent = active === cards.length - 1 ? "Replay" : "Play";
  }
  function show(index: number) {
    if (!Number.isInteger(index) || !cards[index]) index = 0;
    active = index;
    cards.forEach((card, i) => {
      card.hidden = i !== active;
      if (i === active) buttons[i].setAttribute("aria-current", "step");
      else buttons[i].removeAttribute("aria-current");
    });
    back.disabled = active === 0;
    next.disabled = active === cards.length - 1;
    position.textContent = (active + 1) + " / " + cards.length;
    if (next.disabled || timer == null) pause();
    buttons[active].scrollIntoView({ block: "nearest", inline: "nearest" });
    try {
      history.replaceState(null, "", "#step-" + (active + 1));
    } catch {}
  }
  function jump(to: number) {
    pause();
    show(to);
  }
  buttons.forEach((button, i) => button.addEventListener("click", (event) => {
    event.preventDefault();
    jump(i);
  }));
  back.onclick = () => jump(active - 1);
  next.onclick = () => jump(active + 1);
  play.onclick = () => {
    if (timer != null) return pause();
    if (next.disabled) show(0);
    play.textContent = "Pause";
    timer = window.setInterval(() => show(active + 1), 2700);
  };
  document.addEventListener("keydown", (event) => {
    if (event.ctrlKey || event.altKey || event.metaKey) return;
    if (event.key === "Escape") pause();
    if (event.key === "j" && !next.disabled) jump(active + 1);
    if (event.key === "k" && !back.disabled) jump(active - 1);
  });
  document.addEventListener("visibilitychange", pause);
  window.addEventListener("resize", () => {
    buttons[active].scrollIntoView({ block: "nearest", inline: "nearest" });
  });
  const readHash = () => jump(Number(location.hash.slice(6)) - 1);
  window.addEventListener("hashchange", readHash);
  readHash();
}

function source(stop: Stop) {
  if (!stop.excerpt) return null;
  const { start, lines } = stop.excerpt;
  let comment = false;
  const rows = lines.map((line, index) => {
    const n = start + index;
    const row = h("code", { class: n === stop.line ? "at" : "" }, h("i", null, n));
    const colors = new Uint8Array(line.length);
    comment = lexLine(line, comment, colors);
    for (let i = 0; i < line.length;) {
      let j = i + 1;
      while (j < line.length && colors[j] === colors[i]) j++;
      const text = line.slice(i, j);
      row.append(colors[i] ? h("span", { class: "t" + colors[i] }, text) : text);
      i = j;
    }
    return row;
  });
  return h("pre", { tabindex: 0 }, rows);
}

export function reportPage(stops: Stop[], possible: boolean) {
  const title = stops.length === 1 ? stops[0].title : stops[0].title + " → " + stops[stops.length - 1].title;
  const controls = h("div", { class: "controls" },
    h("button", { id: "back" }, "Previous"), h("button", { id: "play", hidden: stops.length < 2 }, "Play"),
    h("button", { id: "next" }, "Next"), h("output", { id: "position" }),
  );
  const header = h("header", null, h("b", null, "callmap"), h("span", null, "Offline path"), controls);
  const list = h("nav", { "aria-label": "Path steps" });
  const cards = h("div", { "aria-live": "polite" });
  let step = 0;
  for (const [i, stop] of stops.entries()) {
    const ref = stop.path + (stop.line ? ":" + stop.line : "");
    if (!stop.proof) step++;
    const kind = stop.proof ? "Callback assignment" : "Step " + step;
    const id = "step-" + (i + 1);
    const cls = stop.proof ? "proof" : "";
    list.append(h("a", { href: "#" + id, class: cls }, h("i", null, stop.proof ? "↳" : step),
      h("div", null, h("strong", null, stop.title), h("small", null, stop.proof ? kind : ref))));
    cards.append(h("article", { id, class: cls },
      h("section", null, h("b", null, kind), h("h2", null, stop.title), h("p", null, stop.detail)),
      h("div", { class: "location" }, ref), source(stop)));
  }
  const body = h("body", null, header, h("main", null, h("h1", null, title),
    possible ? h("p", null, "Possible path. The callback used at runtime depends on program state.") : null,
    h("div", { class: "grid" }, list, cards)),
    h("footer", null, "J next · K previous · Esc pause · Print to include every step"));
  const head = h("head", null, h("meta", { charset: "utf-8" }),
    h("meta", { name: "viewport", content: "width=device-width,initial-scale=1" }),
    h("meta", { "http-equiv": "Content-Security-Policy",
      content: "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; base-uri 'none'; form-action 'none'" }),
    h("title", null, title), h("style", null, style));
  body.append(h("script", null, "(" + reader.toString() + ")()"));
  return "<!doctype html>" + h("html", { lang: "en" }, head, body).outerHTML;
}
