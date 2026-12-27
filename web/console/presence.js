// Who is in the session (design/console.md §4.8, C4), in the console's
// header: a chip for each agent, with what it does ("running louvain ·
// 4.2 s", ticking from its `since`, with Cancel; "waiting on you · 1
// proposal"; "idle"; "paused"), Pause or Resume for the agents, and a disc
// with this page's user's initials. Shown only when the session has the
// `clients` capability and an agent is in it.
//
//   import { mountPresence } from "/console/presence.js";
//   const presence = mountPresence(document.getElementById("presence"));
//   presence.state()   // for tests: {shown, agents: [{name, text}], pause, you}
//
// Pause holds every agent's requests that have not started (agent.pause),
// and Resume runs them (agent.resume); Cancel stops what that agent runs now
// (cancel {client}). Only a human may do either: this page is one.
import { paired } from "./paired.js";

const PAUSE = '<svg viewBox="0 0 16 16" aria-hidden="true"><g fill="currentColor"><rect x="4" y="3.5" width="2.6" height="9" rx="0.8"/><rect x="9.4" y="3.5" width="2.6" height="9" rx="0.8"/></g></svg>';
const RESUME = '<svg viewBox="0 0 16 16" aria-hidden="true"><path d="M5 3.6v8.8a.6.6 0 0 0 .9.5l7-4.4a.6.6 0 0 0 0-1L5.9 3.1a.6.6 0 0 0-.9.5Z" fill="currentColor"/></svg>';

const el = (tag, className, attrs = {}, html) => {
  const node = document.createElement(tag);
  if (className) node.className = className;
  for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, v);
  if (html !== undefined) node.innerHTML = html;
  return node;
};

/** A name's initials, for its disc: "Chris Lee" → "CL", "You" → "Y", "claude" → "C". */
export function initials(name) {
  const words = String(name ?? "").trim().split(/[\s._-]+/).filter(Boolean);
  if (!words.length) return "?";
  return (words.length === 1 ? words[0][0] : words[0][0] + words.at(-1)[0]).toUpperCase();
}

/** A time running, short: "4.2 s", "1 min 5 s". */
export function since(ms) {
  ms = Math.max(0, ms);
  return ms < 60_000 ? `${(ms / 1000).toFixed(1)} s` : `${Math.floor(ms / 60_000)} min ${Math.floor((ms % 60_000) / 1000)} s`;
}

/** What an agent does, in words (without the time, which ticks beside it). */
export function doing(p) {
  if (p.state === "paused") return p.waiting ? `paused · ${p.waiting} ${p.waiting === 1 ? "proposal" : "proposals"} waiting` : "paused";
  if (p.state === "running") return `running ${p.doing ?? "a step"}`;
  if (p.state === "waiting" || p.waiting) return `waiting on you · ${p.waiting} ${p.waiting === 1 ? "proposal" : "proposals"}`;
  if (p.state === "listening" || p.listening) return "listening for your note";
  return "idle";
}

/** The presence chip in `mount` (the header's): see the top of this file. */
export function mountPresence(mount) {
  mount.replaceChildren();
  mount.hidden = true;
  mount.setAttribute("role", "group");
  mount.setAttribute("aria-label", "Who is in this session");
  const chip = el("div", "presence-chip");
  const agents = el("div", "presence-agents");
  const pause = el("button", "presence-pause", { type: "button" });
  pause.addEventListener("click", async () => {
    const paused = pause.dataset.paused === "true";
    pause.disabled = true;
    try {
      await (paused ? paired.resume() : paired.pause());
    } catch (e) {
      console.warn(`${paused ? "resume" : "pause"}: ${e.message}`);
    } finally {
      pause.disabled = false;
    }
  });
  chip.append(agents, pause);
  const you = el("span", "presence-you");
  const live = el("span", "visually-hidden", { role: "status" });
  mount.append(chip, you, live);

  /** Each agent's row, by client id: {row, text, time, cancel, presence}. */
  const rows = new Map();
  let ticking = null;

  function render() {
    const list = paired.capable("clients") ? paired.agents : [];
    mount.hidden = list.length === 0;
    document.body.classList.toggle("paired", list.length > 0);
    for (const [id, r] of rows) {
      if (!list.some((p) => p.id === id)) {
        r.row.remove();
        rows.delete(id);
      }
    }
    for (const p of list) {
      let r = rows.get(p.id);
      if (!r) {
        const row = el("span", "presence-agent");
        const disc = el("span", "presence-disc agent", { "aria-hidden": "true" });
        const name = el("span", "presence-name");
        const text = el("span", "presence-doing");
        const time = el("span", "presence-time");
        const cancel = el("button", "presence-cancel", { type: "button" }, "Cancel");
        cancel.addEventListener("click", () => {
          cancel.disabled = true;
          paired
            .stop(p.id)
            .catch((e) => console.warn(`cancel: ${e.message}`))
            .finally(() => (cancel.disabled = false));
        });
        row.append(disc, name, text, time, cancel);
        agents.append(row);
        r = { row, disc, name, text, time, cancel };
        rows.set(p.id, r);
      }
      const was = r.presence;
      r.presence = p;
      r.disc.textContent = initials(p.name);
      r.name.textContent = p.name;
      const words = doing(p);
      r.text.textContent = words;
      r.text.title = words;
      r.row.dataset.state = p.state;
      const running = p.state === "running" && p.since;
      r.time.hidden = !running;
      // (The wasm engine can stop nothing.)
      r.cancel.hidden = p.state !== "running" || !paired.session.canCancel;
      r.cancel.setAttribute("aria-label", `Cancel what ${p.name} runs: ${p.doing ?? "a step"}`);
      if (was?.state !== p.state) live.textContent = `${p.name}: ${words}`;
    }
    const paused = list.some((p) => p.state === "paused");
    pause.dataset.paused = String(paused);
    // Only when it changes: a click is lost if what it pressed is replaced before the release.
    const label = `${paused ? RESUME : PAUSE}<span>${paused ? "Resume" : "Pause"}</span>`;
    if (pause.dataset.label !== label) pause.innerHTML = pause.dataset.label = label;
    pause.title = paused ? "Run the agents' held requests, in the order they came" : "Hold the agents' requests that have not started; yours still run";
    pause.hidden = !paired.capable("pause");
    const me = paired.me;
    you.textContent = initials(me?.name ?? "You");
    you.title = `You: ${me?.name ?? "You"}`;
    you.setAttribute("aria-label", `You: ${me?.name ?? "You"}`);
    tick();
    clearInterval(ticking);
    ticking = list.some((p) => p.state === "running" && p.since) ? setInterval(tick, 100) : null;
  }

  function tick() {
    for (const r of rows.values()) {
      const p = r.presence;
      if (p?.state === "running" && p.since) r.time.textContent = `· ${since(Date.now() - p.since)}`;
    }
  }

  paired.on("presence", render);
  paired.on("connect", render);
  render();

  return {
    element: mount,
    /** For tests: what the chip says. */
    state: () => ({
      shown: !mount.hidden,
      agents: [...rows.values()].map((r) => ({ name: r.name.textContent, text: r.text.textContent, time: r.time.hidden ? null : r.time.textContent, cancel: !r.cancel.hidden, state: r.presence?.state })),
      pause: pause.hidden ? null : pause.textContent,
      you: you.textContent,
    }),
  };
}
