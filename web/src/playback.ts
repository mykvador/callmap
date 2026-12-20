import { h } from "./dom.ts";
import { icon, tool } from "./icons.ts";

export type Frame = {
  button: HTMLButtonElement;
  title: string;
  step: number;
  proof?: number;
  open: (reveal: boolean) => Promise<void>;
};

export function playback(
  mount: HTMLElement,
  frames: Frame[],
  start: number,
  select: (frame: Frame) => void,
  error: () => void,
) {
  mount.replaceChildren();
  if (!frames.length) return;

  let at = Math.max(0, start);
  let play: AbortController | undefined;
  let timer: number | undefined;
  const position = h("span", { class: "frame-number" });
  const title = h("span", { class: "frame-title" });
  const prev = tool("previous", "Previous line in path (K)", () => jump(at - 1));
  const next = tool("next", "Next line in path (J)", () => jump(at + 1));
  const toggle = tool("play", "Play path", () => (play ? pause() : run()));
  prev.classList.add("frame-prev");
  next.classList.add("frame-next");
  toggle.classList.add("frame-play");
  const bar = h(
    "div",
    { class: "playback", role: "group", "aria-label": "Follow source lines" },
    prev,
    toggle,
    next,
    position,
    title,
  );
  if (frames.length > 1) mount.append(bar);

  function paint() {
    const frame = frames[at];
    prev.disabled = at === 0;
    next.disabled = at === frames.length - 1;
    const action = play ? "Pause path" : next.disabled ? "Replay path" : "Play path";
    toggle.title = action;
    toggle.setAttribute("aria-label", action);
    toggle.replaceChildren(icon(play ? "pause" : next.disabled ? "reset" : "play"));
    title.textContent = title.title = frame.title;
    position.textContent = at + 1 + " / " + frames.length;
    bar.classList.toggle("proof", !!frame.proof);
    bar.classList.toggle("playing", !!play);
    bar.style.setProperty("--progress", String((at + 1) / frames.length));
  }

  function pause() {
    window.clearTimeout(timer);
    play?.abort();
    play = undefined;
    paint();
  }

  function run() {
    play = new AbortController();
    const { signal } = play;
    document.addEventListener("visibilitychange", pause, { signal });
    document.addEventListener(
      "pointerdown",
      (e) => {
        if (!bar.contains(e.target as Node)) pause();
      },
      { signal, capture: true },
    );
    document.addEventListener(
      "keydown",
      (e) => {
        if (e.key === "Escape" || !bar.contains(e.target as Node)) pause();
      },
      { signal },
    );
    show(next.disabled ? 0 : at, signal);
  }

  async function show(index: number, playing?: AbortSignal, reveal = true) {
    if (playing?.aborted) return;
    if (!frames[index]?.button.isConnected || (document.hidden && playing)) {
      pause();
      return;
    }
    at = index;
    const frame = frames[index];
    const via = frame.button.closest("details");
    if (via) via.open = true;
    select(frame);
    paint();
    frame.button.scrollIntoView({ block: "nearest", inline: "nearest" });
    try {
      await frame.open(reveal);
    } catch {
      if (frame.button.isConnected && at === index) {
        pause();
        error();
      }
      return;
    }
    if (!playing || playing.aborted) return;
    if (next.disabled || !bar.isConnected) pause();
    else timer = window.setTimeout(() => show(at + 1, playing), 2400);
  }

  function jump(index: number) {
    pause();
    show(index);
  }

  frames.forEach((frame, i) => {
    frame.button.onclick = () => jump(i);
  });
  paint();
  show(at, undefined, false);
}
