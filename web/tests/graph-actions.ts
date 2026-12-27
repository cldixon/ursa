// Acting on the nodes of the Graph view (URSA-28), in the Web Shell: dragging
// a node to pin it, hiding, the context menu, the keyboard map and the list of
// the nodes. tests/e2e.ts runs it (graphActions) on a page of its own; alone,
// over `ursa serve`:
//
//   bun tests/graph-actions.ts [port] [ursa binary] [shots dir]
//
// Build dist/ first (bun scripts/build.ts --no-engine). With a shots dir it
// saves graph-pin.png and graph-menu.png there.
import { chromium, type Page } from "playwright";
import { join } from "node:path";
import { cargoTargetDir, DATA_DIR, WEB } from "../scripts/common";
import { GRAPH_KEYS } from "../public/graph-menu.js";

type Check = (ok: boolean, label: string, detail?: string) => void;
const HOP = "SELECT * FROM hop(karate, seeds => [0], steps => 1, direction => 'both')";

/** Everything here, on `p`: a Web Shell page with the karate graph and nothing drawn. */
export async function graphActions(p: Page, check: Check, shots?: string) {
  const info = (): Promise<any> => p.evaluate(() => (window as any).ursaShell.graph());
  const place = (id: number): Promise<{ x: number; y: number; index: number; hidden: boolean } | null> => p.evaluate((id) => (window as any).ursaShell.graphNodePlace(id), id);
  /** Where every node is in the layout, by key. */
  const placement = async (): Promise<Record<string, [number, number]>> =>
    p.evaluate(() => {
      const { ids, xy } = (window as any).ursaShell.graphPlacement();
      return Object.fromEntries(ids.map((id: string, i: number) => [id, [xy[i], xy[i + ids.length]]]));
    });
  const screen = (): Promise<string> => p.evaluate(() => (window as any).ursaShell.screen());
  const settled = async () => {
    await p.evaluate(() => (window as any).ursaShell.idle());
    await p.waitForFunction(
      () => {
        const g = (window as any).ursaShell.graph();
        return g && g.frames > 0 && g.layoutDone && !g.pending && !g.busy.length && !g.fitting && !g.room.waits;
      },
      null,
      { timeout: 60_000, polling: 50 },
    );
  };
  // (A function, not a string: the page's policy refuses eval.)
  const until = (what: () => unknown) =>
    p.waitForFunction(what, null, { timeout: 10_000, polling: 30 }).then(
      () => true,
      () => false,
    );
  const run = async (line: string) => {
    await p.focus("#terminal textarea");
    await p.keyboard.type(line);
    await p.keyboard.press("Enter");
    await settled();
  };
  const canvas = p.locator("#graph-stage canvas");
  const selected = async () => (await info()).selection.map((n: any) => Number(n.id));
  const focused = () => p.evaluate(() => (document.activeElement?.tagName === "CANVAS" ? "canvas" : document.activeElement?.getAttribute("role") ?? document.activeElement?.className ?? ""));
  const near = (a: [number, number], b: [number, number]) => Math.hypot(a[0] - b[0], a[1] - b[1]);

  await run(`.graph ${HOP}`);
  await until(() => (window as any).ursaShell.graph()?.notShownKnown === true);
  // (Again after each `.graph`: the lines over the canvas can change its height.)
  let box = (await canvas.boundingBox())!;
  const at = async (id: number) => {
    const q = (await place(id))!;
    return { x: box.x + q.x, y: box.y + q.y };
  };
  const drag = async (from: { x: number; y: number }, by: [number, number]) => {
    await p.mouse.move(from.x, from.y);
    await p.mouse.down();
    await p.mouse.move(from.x + by[0], from.y + by[1], { steps: 8 });
    await p.mouse.up();
  };
  const camera = async () => (await info()).camera.join();

  // --- Pinning, by a drag --------------------------------------------------
  const before = await placement();
  const cameraBefore = await camera();
  const start = await at(5);
  // Towards the middle of the view, so that it stays in it.
  const by: [number, number] = [start.x > box.x + box.width / 2 ? -90 : 90, start.y > box.y + box.height / 2 ? -60 : 60];
  await drag(start, by);
  await until(() => (window as any).ursaShell.graph()?.pinned.length === 1);
  await settled();
  const dropped = await placement();
  {
    const now = await at(5);
    const line = /from the graph\s+ursa> (\.pin 5 AT -?[\d.]+ -?[\d.]+)\s+Pinned 5 at /.exec((await screen()).replace(/\n/g, " "))?.[1];
    const i = await info();
    check(
      i.pinned.join() === "5" && Math.hypot(now.x - start.x - by[0], now.y - start.y - by[1]) < 1 && !!line,
      "dragging a node moves it, and pins it where it is dropped: .pin ID AT x y is echoed",
      `${line ?? (await screen()).split("\n").slice(-4).join(" | ")}; off by ${Math.hypot(now.x - start.x - by[0], now.y - start.y - by[1]).toFixed(2)} px`,
    );
    const others = Object.keys(before).filter((id) => id !== "5" && near(before[id], dropped[id]) > 0);
    check((await camera()) === cameraBefore && i.selection.length === 0 && others.length === 0, "a drag of a node moves no other node and no camera, and selects nothing", `${others.length} others moved`);
    check(/^Pinned 5 at /.test(i.said), "the pin is said in a live region", i.said);
  }
  {
    await p.mouse.move(box.x + 3, box.y + box.height - 3);
    await p.waitForTimeout(300);
    if (shots) await p.screenshot({ path: `${shots}/graph-pin.png` });
  }
  // The next expansions leave it where it was dropped: one that runs the layout.
  await run(".expand 31");
  const grown = await placement();
  check((await info()).nodes === 22 && near(grown[5], dropped[5]) === 0 && (await info()).pinned.join() === "5", "a dragged node stays where it was dropped through the next expansion", `${(await info()).nodes} nodes; moved ${near(grown[5], dropped[5])}`);
  await run(".expand 33");
  check(near((await placement())[5], dropped[5]) === 0, "and through the one after it");
  await run(".undo");
  await run(".undo");
  await run(".undo");
  {
    const back = await placement();
    const moved = Math.max(...Object.keys(before).map((id) => near(before[id], back[id])));
    check((await info()).pinned.length === 0 && moved === 0, ".undo of the pin puts the node back where the drag began", `moved ${moved}`);
  }
  await run(".redo");
  check((await info()).pinned.join() === "5" && near((await placement())[5], dropped[5]) === 0, ".redo pins it again, where it was dropped");

  // --- A press that is no drag, and one on empty space ----------------------
  {
    const p31 = await at(31);
    await drag(p31, [2, 1]);
    await until(() => (window as any).ursaShell.graph()?.selection.length === 1);
    const same = (await selected()).join() === "31" && (await info()).pinned.join() === "5";
    check(same, "a click on a node that slips by a pixel or two still selects it", JSON.stringify(await selected()));
    await settled();
    // Empty space: the corner with no node near it.
    const cam = await camera();
    const spot = await p.evaluate(() => {
      const c = document.querySelector("#graph-stage canvas")!;
      for (let y = 20; y < c.clientHeight - 20; y += 15) for (let x = 20; x < c.clientWidth / 2; x += 15) if ((window as any).ursaShell.graphNodeAt(x * devicePixelRatio, y * devicePixelRatio) === null && document.elementFromPoint(c.getBoundingClientRect().x + x, c.getBoundingClientRect().y + y) === c) return { x, y };
      return null;
    });
    await drag({ x: box.x + spot!.x, y: box.y + spot!.y }, [40, 25]);
    check((await camera()) !== cam && (await info()).pinned.join() === "5", "dragging empty space pans, and pins nothing");
    await settled();
    // Esc while a node is dragged: it goes back.
    const was = (await placement())[31];
    const q = await at(31);
    await canvas.focus();
    await p.mouse.move(q.x, q.y);
    await p.mouse.down();
    await p.mouse.move(q.x + 40, q.y + 40, { steps: 4 });
    await p.keyboard.press("Escape");
    await p.mouse.move(q.x + 60, q.y + 60, { steps: 2 });
    await p.mouse.up();
    await settled();
    check(near((await placement())[31], was) === 0 && (await info()).pinned.join() === "5", "Esc during a drag puts the node back, and pins nothing");
  }

  // --- The keyboard alone --------------------------------------------------
  await p.mouse.move(box.x - 40, box.y + 5);
  await canvas.focus();
  await p.keyboard.press("Escape");
  await settled();
  const press = async (key: string) => {
    await p.keyboard.press(key);
    await settled();
  };
  const tried = new Set<string>();
  const key = async (name: string, press_: string) => {
    tried.add(name);
    await press(press_);
  };
  {
    // Alt+arrows: from the middle, and then that way.
    await key("Alt+Arrows", "Alt+ArrowRight");
    const [first] = await selected();
    const a = (await place(first))!;
    const went: string[] = [];
    let ok = first !== undefined;
    for (const [arrow, dx, dy] of [["ArrowRight", 1, 0], ["ArrowLeft", -1, 0], ["ArrowUp", 0, -1], ["ArrowDown", 0, 1]] as const) {
      const [from] = await selected();
      const f = (await placement())[from];
      await press(`Alt+${arrow}`);
      const [to] = await selected();
      const t = (await placement())[to];
      // (The layout's y goes up.)
      if (to !== from && (t[0] - f[0]) * dx - (t[1] - f[1]) * dy <= 0) ok = false;
      went.push(`${from} ${arrow} ${to}`);
    }
    check(ok && !!a, "Alt and an arrow select the nearest node that way", went.join(", "));
  }
  // Node 5's neighbours here are 0, 6 and 10 (16 is not drawn).
  await run(".find 5");
  await canvas.focus();
  {
    const seen: number[] = [];
    for (let i = 0; i < 3; i++) {
      await key("]", "]");
      seen.push((await selected())[0]);
    }
    await key("[", "[");
    check(seen.join() === "0,6,10" && (await selected())[0] === 6, "] goes through a node's neighbours, and [ goes back", `${seen} then ${await selected()}`);
  }
  await run(".find 2");
  await canvas.focus();
  const base = await info();
  await key("Enter", "Enter");
  const more = await info();
  check(base.nodes === 17 && more.nodes === 21, "keyboard: Enter expands the selection", `${base.nodes} -> ${more.nodes} nodes`);
  await key("h", "h");
  check((await place(2))?.hidden === true && (await info()).nodes === 20 && (await info()).selection.length === 0 && /^Hid 2: 1 node and \d+ edges gone/.test((await info()).said), "keyboard: h hides the selection, and says so", (await info()).said);
  await key("u", "u");
  check((await place(2))?.hidden === false && (await info()).nodes === 21 && /^Undid \.hide 2/.test((await info()).said), "keyboard: u undoes it, and says so", (await info()).said);
  await key("U", "Shift+U");
  check((await info()).nodes === 20, "keyboard: U does it again");
  await key("Ctrl+Z", "Control+z");
  check((await info()).nodes === 21, "keyboard: Ctrl+Z undoes");
  await key("Ctrl+Shift+Z", "Control+Shift+Z");
  check((await info()).nodes === 20, "keyboard: Ctrl+Shift+Z does it again");
  await press("u");
  await run(".find 7");
  await canvas.focus();
  await key("p", "p");
  check((await info()).pinned.map(Number).includes(7), "keyboard: p pins the selection", JSON.stringify((await info()).pinned));
  const at7 = (await placement())[7];
  await p.keyboard.press("p");
  await until(() => (window as any).ursaShell.graph()?.pinned.length === 1);
  await settled();
  check(!(await info()).pinned.map(Number).includes(7) && near((await placement())[7], at7) === 0, "keyboard: p again lets it go, where it is");
  await press("u");
  check((await info()).pinned.map(Number).includes(7), "keyboard: and u pins it again");
  await key("Delete", "Delete");
  check((await place(7))?.hidden === true, "keyboard: Delete hides too");
  await press("u");
  await run(".find 7");
  await canvas.focus();
  await p.keyboard.press("Alt+ArrowLeft");
  await key("H", "Shift+H");
  {
    const [kept] = await selected();
    check((await info()).nodes === 1 && (await screen()).includes(`.hide others ${kept}`), "keyboard: H hides the others, naming the node kept, so the command can be replayed", `${(await info()).nodes} shown`);
  }
  await press("u");
  // `.hide others` typed: the selection is what it keeps.
  await run(".find 7");
  await run(".hide others");
  check((await info()).nodes === 1 && (await selected()).join() === "7", ".hide others keeps the selection", JSON.stringify(await selected()));
  await run(".undo");
  await canvas.focus();

  // --- The menu ------------------------------------------------------------
  const menu = () =>
    p.evaluate(() => {
      const m = document.querySelector(".graph-menu");
      if (!m) return null;
      const items = [...m.querySelectorAll("[role=menuitem]")];
      const r = m.getBoundingClientRect();
      return {
        role: m.getAttribute("role"),
        name: m.getAttribute("aria-label"),
        items: items.map((i) => i.querySelector(".what")!.textContent),
        named: items.every((i) => !!i.querySelector(".what")!.textContent!.trim() && i.getAttribute("tabindex") === "-1"),
        others: [...m.children].filter((c) => !["menuitem", "separator"].includes(c.getAttribute("role") ?? "") && c.getAttribute("aria-hidden") !== "true").length,
        focus: items.indexOf(document.activeElement!),
        inside: r.left >= 0 && r.top >= 0 && r.right <= innerWidth && r.bottom <= innerHeight,
      };
    });
  /** Choose `label` in the menu of the selection, by the keyboard. */
  const choose = async (label: string, open = "Shift+F10") => {
    await p.keyboard.press(open);
    const m = await menu();
    const i = m?.items.indexOf(label) ?? -1;
    if (i < 0) throw new Error(`the menu has no ${label}: ${JSON.stringify(m)}`);
    await p.keyboard.press("Home");
    for (let k = 0; k < i; k++) await p.keyboard.press("ArrowDown");
    await p.keyboard.press("Enter");
    await settled();
  };
  await run(".unpin all");
  await run(".find 7");
  await canvas.focus();
  tried.add("Menu");
  tried.add("Shift+F10");
  await p.keyboard.press("ContextMenu");
  {
    const m = await menu();
    const want = ["Expand", "Expand all", "Hide", "Hide others", "Pin", "Path from here", "Path to here", "Inspect", "Copy id"];
    check(m?.role === "menu" && m.name === "node 7" && m.named && m.others === 0 && m.inside && JSON.stringify(m.items) === JSON.stringify(want), "the menu key opens a menu of the selected node: a menu with a name, and its items", JSON.stringify(m));
    await p.keyboard.press("ArrowDown");
    const down = (await menu())?.focus;
    await p.keyboard.press("End");
    const end = (await menu())?.focus;
    await p.keyboard.press("ArrowDown");
    const round = (await menu())?.focus;
    await p.keyboard.press("i");
    const letter = (await menu())?.focus;
    check(m?.focus === 0 && down === 1 && end === want.length - 1 && round === 0 && letter === 7, "the arrows, Home, End and a letter move through the menu", `${[m?.focus, down, end, round, letter]}`);
    await p.keyboard.press("Escape");
    check((await menu()) === null && (await focused()) === "canvas" && (await selected()).join() === "7", "Esc closes the menu, back on the canvas, the selection kept", await focused());
  }
  {
    // Each of its actions, by the keyboard.
    const n = (await info()).nodes;
    const done: string[] = [];
    const did = (ok: boolean, what: string) => done.push(ok ? what : `NOT ${what}`);
    await choose("Pin");
    did((await info()).pinned.map(Number).join() === "7", "Pin");
    await choose("Unpin");
    did((await info()).pinned.length === 0, "Unpin");
    await choose("Hide");
    did((await info()).nodes === n - 1, "Hide");
    await press("u");
    await run(".find 32");
    await canvas.focus();
    await choose("Expand");
    did((await info()).nodes > n, "Expand");
    await press("u");
    await choose("Expand all");
    did((await info()).nodes > n && (await screen()).includes(".expand 32 LIMIT 5000"), "Expand all");
    await choose("Hide others");
    did((await info()).nodes === 1, "Hide others");
    await press("u");
    await choose("Path from here");
    await run(".find 5");
    await canvas.focus();
    await choose("Path to here from 32");
    did(/\.path 32 5\s+[+-]\d+ nodes?, /.test(await screen()) && (await info()).nodes >= n, "Path");
    await p.context().grantPermissions(["clipboard-read", "clipboard-write"]).catch(() => {});
    await choose("Copy id");
    await until(() => /^Copied/.test((window as any).ursaShell.graph()?.said));
    did((await p.evaluate(() => navigator.clipboard.readText())) === "5" && /^Copied 5$/.test((await info()).said), "Copy id");
    await choose("Inspect");
    did(await p.evaluate(() => !!document.activeElement?.closest(".graph-inspector")), "Inspect");
    await p.keyboard.press("Escape");
    check(!done.some((d) => d.startsWith("NOT")), "each action of the menu runs by the keyboard alone", done.join(", "));
  }
  {
    // A right click: on a node it selects it, and on empty space it is the view's menu.
    // (A fresh drawing: nothing is selected.)
    await run(`.graph ${HOP}`);
    box = (await canvas.boundingBox())!;
    const q = await at(6);
    await p.mouse.click(q.x, q.y, { button: "right" });
    const m = await menu();
    check(m?.name === "node 6" && (await selected()).join() === "6" && m.focus === 0, "a right click on a node selects it and opens its menu", JSON.stringify(m?.name));
    if (shots) await p.screenshot({ path: `${shots}/graph-menu.png` });
    await p.mouse.click(box.x + 4, box.y + box.height - 4);
    check((await menu()) === null, "a click elsewhere closes the menu");
    await settled();
    await p.mouse.click(box.x + 4, box.y + box.height - 4, { button: "right" });
    const empty = await menu();
    check(empty?.name === "graph" && empty.inside && empty.items.includes("Undo") && empty.items.includes("Fit the graph"), "a right click on empty space opens the view's menu, inside the window", JSON.stringify(empty));
    await p.keyboard.press("Escape");
  }

  // --- The keys (?), and the other keys it lists ---------------------------
  await canvas.focus();
  await key("?", "?");
  {
    const listed = await p.evaluate(() => {
      const d = document.querySelector(".graph-keys");
      return d && { role: d.getAttribute("role"), name: d.getAttribute("aria-label"), keys: [...d.querySelectorAll("dt")].map((t) => [...t.querySelectorAll("kbd")].map((k) => k.textContent).join(", ")) };
    });
    check(listed?.role === "dialog" && !!listed.name && JSON.stringify(listed.keys) === JSON.stringify(GRAPH_KEYS.map(([k]) => k)), "? lists the keys", JSON.stringify(listed));
    await p.keyboard.press("Escape");
    check((await focused()) === "canvas" && (await p.locator(".graph-keys").count()) === 0, "Esc closes the list, back on the canvas");
  }
  {
    const cameraMoves = async (name: string, k: string) => {
      const was = await camera();
      await key(name, k);
      return (await camera()) !== was;
    };
    const moved = [await cameraMoves("Arrows", "ArrowLeft"), await cameraMoves("+", "+"), await cameraMoves("-", "-"), await cameraMoves("0", "0")];
    await run(".find 6");
    await canvas.focus();
    await p.keyboard.press("ArrowLeft");
    moved.push(await cameraMoves("f", "f"));
    check(moved.every(Boolean), "the arrows, +, -, 0 and f move the camera", JSON.stringify(moved));
    await key("i", "i");
    const inspector = await p.evaluate(() => !!document.activeElement?.closest(".graph-inspector"));
    await p.keyboard.press("Escape");
    await p.keyboard.press("/");
    tried.add("/");
    const search = await p.evaluate(() => document.activeElement?.id === "graph-search-input");
    await p.keyboard.press("Escape");
    await canvas.focus();
    const detail = () => p.evaluate(() => (window as any).ursaShell.graph().cuts.detail);
    const was = await detail();
    await key("a", "a");
    const toggled = (await detail()) !== was;
    await p.keyboard.press("a");
    check(inspector && search && toggled, "i, / and a do what they say", JSON.stringify([inspector, search, toggled]));
  }

  // --- The list of the nodes -----------------------------------------------
  await p.keyboard.press("Escape");
  await canvas.focus();
  await p.keyboard.press("Tab");
  {
    const list = () =>
      p.evaluate(() => {
        const l = document.querySelector(".graph-list")!;
        const rows = [...l.querySelectorAll("[role=option]")];
        return {
          role: l.getAttribute("role"),
          name: l.getAttribute("aria-label"),
          focused: document.activeElement === l,
          wide: (l as HTMLElement).offsetWidth,
          n: rows.length,
          named: rows.every((r) => !!r.textContent!.trim() && !!r.id && r.hasAttribute("aria-selected")),
          active: document.getElementById(l.getAttribute("aria-activedescendant") ?? "")?.textContent ?? null,
          selected: rows.filter((r) => r.getAttribute("aria-selected") === "true").map((r) => r.textContent),
        };
      });
    const l = await list();
    check(l.role === "listbox" && !!l.name && l.focused && l.n === 17 && l.named && l.wide > 100, "Tab from the canvas goes to a listbox of the nodes, seen while it has the focus", JSON.stringify(l));
    await p.keyboard.press("Home");
    await p.keyboard.press("ArrowDown");
    await settled();
    const one = await list();
    await p.keyboard.press("Shift+ArrowDown");
    await settled();
    const two = await selected();
    check(one.selected.length === 1 && one.active === one.selected[0] && two.length === 2, "the arrows select in it, and Shift adds", `${one.active} | ${two}`);
    await press("p");
    const pins = (await info()).pinned.length;
    await press("h");
    const hidden = await list();
    await press("u");
    check(pins === 2 && hidden.n === 15 && hidden.focused && (await list()).n === 17 && (await list()).focused, "the same keys act in it: pin, hide and undo, the focus staying in the list", `${pins} pinned, ${hidden.n} listed`);
    await p.keyboard.press("Shift+F10");
    const m = await menu();
    await p.keyboard.press("Escape");
    check(m !== null && (await list()).focused, "and its menu, which gives the focus back to it");
    if (shots) await p.screenshot({ path: `${shots}/graph-list.png` });
    await canvas.focus();
    check((await list()).wide <= 1, "it is out of sight without the focus");
  }
  // Every key that ? lists was pressed here.
  tried.add("Esc");
  const listedKeys = GRAPH_KEYS.flatMap(([keys]) => keys.split(", "));
  const untried = [...listedKeys.filter((k) => !tried.has(k)), ...[...tried].filter((k) => !listedKeys.includes(k)).map((k) => `${k} (not listed)`)];
  check(untried.length === 0, "the keys that ? lists are the view's keys", untried.join(", "));
  await run(".find 6");
  await canvas.focus();
  await p.keyboard.press("Escape");
  const cleared = (await info()).selection.length === 0;
  await p.keyboard.press("Escape");
  check(cleared && !(await p.evaluate(() => (window as any).ursaShell.graphOpen())), "Esc clears the selection, then closes the view");
}

if (import.meta.main) {
  const port = Number(Bun.argv[2] ?? 8985);
  const bin = Bun.argv[3] || process.env.URSA_BIN || join(cargoTargetDir(), "release", "ursa");
  const shots = Bun.argv[4];
  let failed = 0;
  const server = Bun.spawn([bin, "serve", DATA_DIR, "--port", String(port), "--no-open", "--assets", join(WEB, "dist-console"), "--assets", join(WEB, "dist")], { stdout: "pipe", stderr: "inherit" });
  const reader = server.stdout.getReader();
  let printed = "";
  let token: string | undefined;
  while (!token) {
    const { value, done } = await reader.read();
    if (done) throw new Error(`ursa serve stopped:\n${printed}`);
    printed += new TextDecoder().decode(value);
    token = printed.match(/\?token=([A-Za-z0-9_-]+)(?=\s)/)?.[1];
  }
  const browser = await chromium.launch();
  try {
    const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 2 });
    page.on("pageerror", (e) => (failed++, console.log(`FAIL page error: ${e.message}`)));
    await page.goto(`http://127.0.0.1:${port}/?token=${token}`);
    await page.goto(`http://127.0.0.1:${port}/?dataset=karate`);
    await page.waitForFunction(() => (window as any).ursaShell?.screen().includes("ursa>"), null, { timeout: 60_000 });
    await page.evaluate(() => (window as any).ursaShell.idle());
    await graphActions(
      page,
      (ok, label, detail = "") => {
        if (!ok) failed++;
        console.log(`${ok ? "ok  " : "FAIL"} ${label}${detail ? `: ${detail}` : ""}`);
      },
      shots,
    );
  } finally {
    await browser.close();
    server.kill("SIGINT");
    await server.exited;
  }
  console.log(failed ? `${failed} failed` : "all passed");
  process.exit(failed ? 1 : 0);
}
