// The shell page's plain modules (shell/src/lib/): cell widths, the line
// editor's keys and drawing, the text it writes, and share links. No DOM;
// the e2e test drives them in the page.
//
//   bun test tests/shell-lib.test.ts
import { expect, test } from "bun:test";
import { linkCommands, shareLink } from "../scripts/share-link";
import { after, before, cellWidth } from "../shell/src/lib/cells";
import { drawInput, editKey, type Edit } from "../shell/src/lib/line-editor";
import { decodeCommands, encodeCommands } from "../shell/src/lib/share-link";
import { fitLines, visible, wrapWords } from "../shell/src/lib/text";

test("CJK and emoji take two cells, an emoji sequence or a flag one cluster, a mark none", () => {
  expect(cellWidth("abc")).toBe(3);
  expect(cellWidth("数据")).toBe(4);
  expect(cellWidth("👍")).toBe(2);
  expect(cellWidth("👍🏽")).toBe(2);
  expect(cellWidth("👩‍💻")).toBe(2);
  expect(cellWidth("🇫🇷")).toBe(2);
  expect(cellWidth("é")).toBe(1);
});

test("the cursor moves and deletes by the character as seen", () => {
  const s = "a👩‍💻é🇫🇷";
  expect(after(s, 1)).toBe(1 + "👩‍💻".length);
  expect(before(s, s.length)).toBe(s.length - "🇫🇷".length);
  const e: Edit = { text: s, cursor: s.length };
  const r = editKey(e, "\x7f");
  expect(r && "edit" in r && r.edit.text).toBe("a👩‍💻é");
});

test("the keys", () => {
  const e: Edit = { text: "select 1\nfrom t", cursor: 15 };
  const edit = (data: string, from = e) => {
    const r = editKey(from, data);
    return r && "edit" in r ? r.edit : r;
  };
  expect(edit("\x01")).toEqual({ text: e.text, cursor: 9 });
  expect(edit("\x1b[A")).toEqual({ text: e.text, cursor: 6 });
  expect(edit("\x1b[B")).toEqual({ action: "history-down" });
  expect(edit("\x1b[A", { text: "x", cursor: 1 })).toEqual({ action: "history-up" });
  expect(edit("\x15")).toEqual({ text: "select 1\n", cursor: 9 });
  expect(edit("\x17")).toEqual({ text: "select 1\nfrom ", cursor: 14 });
  expect(edit("\x0b", { text: "abc", cursor: 1 })).toEqual({ text: "a", cursor: 1 });
  expect(edit("\r")).toEqual({ action: "submit" });
  expect(edit("\x03")).toEqual({ action: "cancel" });
  expect(edit("\x0c")).toEqual({ action: "clear" });
  expect(edit("a\r\nb", { text: "", cursor: 0 })).toEqual({ text: "a\nb", cursor: 3 });
  expect(edit("\x7f", { text: "", cursor: 0 })).toBeNull();
});

test("the input is drawn after the prompt, the cursor where it is", () => {
  const drawn = drawInput({ text: "ab\ncd", cursor: 1, prompt: "> ", promptColor: ["", ""], colors: [], cols: 80, cursorRow: 0 });
  expect(drawn.out).toBe("\r\x1b[J> ab\r\n  cd\x1b[1A\r\x1b[3C");
  expect(drawn.cursorRow).toBe(0);
  // A line that fills its row exactly is wrapped, so the cursor can go below.
  expect(drawInput({ text: "abc", cursor: 3, prompt: "> ", promptColor: ["", ""], colors: [], cols: 5, cursorRow: 0 }).cursorRow).toBe(1);
});

test("text for the terminal", () => {
  expect(visible("a\x1b[2Jb\r")).toBe("a\\u{1b}[2Jb\\r");
  expect(wrapWords("one two three", 7)).toEqual(["one two", "three"]);
  expect(fitLines("SELECT 'a b c d' FROM t", 12)).toEqual(["SELECT", "  'a b c d'", "  FROM t"]);
  expect(fitLines(".graph karate SIZE BY pagerank", 10)).toEqual([".graph karate SIZE BY pagerank"]);
});

test("share links: the page's codec reads the docs' links, and they read its", () => {
  const commands = ["SELECT 'données ✓';", ".graph karate"];
  const hash = encodeCommands(commands);
  expect(decodeCommands(hash)).toEqual(commands);
  expect(shareLink(commands, "https://x")).toBe(`https://x/${hash}`);
  expect(linkCommands(`https://x/${hash}`)).toEqual(commands);
  expect(decodeCommands("#run=!!")).toEqual([]);
  expect(decodeCommands("#run=bm90IGpzb24")).toEqual([]);
});
