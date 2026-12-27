// The layer around the Console's core (core.js) that lets a visitor pick
// example data: a menu in the header, and nothing else. The Console inside
// knows nothing of it. Take this script away for core.js's `start()`, and what
// is left is the Console.
//
// `?dataset=karate` opens a dataset (examples.js, built from demo/datasets.ts):
// in a session of this page's own, so that its tables never mix with yours,
// with its files put in the session (`addFile`) and its definitions run. It
// opens on its first graph, as if picked in the Console's list. Picking another
// is a page load. Under `ursa serve`, the address with no dataset is your data:
// the server's shared session. The hosted page (ursa-examples in its head) has
// no such session, and opens the first dataset.
import { DATASETS } from "./examples.js";
import { el, session, start } from "./core.js";

const HOSTED = Boolean(document.querySelector('meta[name="ursa-examples"]'));
const asked = new URLSearchParams(location.search).get("dataset");
const dataset = DATASETS.find((d) => d.id === asked) ?? (HOSTED ? DATASETS[0] : null);

// ---------------------------------------------------------------- the menu

const button = el("button", "demo-button", "", { type: "button", popovertarget: "demo-menu", id: "demo-button" });
button.innerHTML = '<svg viewBox="0 0 12 12" aria-hidden="true"><path d="M3 4.5 6 7.5 9 4.5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>';
button.prepend(el("span", "", dataset?.title ?? "Your data"));
const menu = el("nav", "demo-menu", "", { popover: "", id: "demo-menu", "aria-label": "Data" });
const item = (title, note, href, here) => {
  const a = el("a", "", "", { href, ...(here ? { "aria-current": "page" } : {}) });
  a.append(el("b", "", title), el("span", "", note));
  return a;
};
if (!HOSTED) menu.append(item("Your data", "What this session has: your files and tables", location.pathname, !dataset));
menu.append(...DATASETS.map((d) => item(d.title, d.note, `?dataset=${d.id}`, d === dataset)));
// Under its button, wherever the name before it ends.
menu.addEventListener("beforetoggle", () => menu.style.setProperty("--menu-left", `${button.offsetLeft}px`));
document.querySelector(".core-title").after(button, menu);

// ---------------------------------------------------------------- the data

/** Put the dataset's files and definitions in the session. */
async function load() {
  await Promise.all(
    dataset.files.map(async (name) => {
      const response = await fetch(`/usecases/console-${dataset.id}/${name}`);
      if (!response.ok) throw new Error(`${name}: ${response.status}`);
      await session.run("addFile", { name }, { parts: [{ name: "file", kind: "bytes", bytes: await response.arrayBuffer() }] });
    }),
  );
  await session.run("query", { sql: dataset.setup, rows: 0 });
}

start(dataset ? { own: true, load, open: ({ here, look }) => look(here.find((t) => t.graph) ?? here[0]) } : {});
