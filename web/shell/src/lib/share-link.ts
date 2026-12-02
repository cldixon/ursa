// Share links: a fragment, `#run=…`, holding the session's commands as a
// JSON array of strings, UTF-8, base64url with no padding (as
// scripts/share-link.ts makes them for the docs).

/** The fragment that replays `commands`. */
export function encodeCommands(commands: string[]): string {
  const encoded = btoa(unescape(encodeURIComponent(JSON.stringify(commands))))
    .replace(/\+/g, "-")
    .replace(/\//g, "_")
    .replace(/=+$/, "");
  return `#run=${encoded}`;
}

/** The commands a fragment replays: none if it is not a share link's. */
export function decodeCommands(hash: string): string[] {
  const m = hash.match(/^#run=([A-Za-z0-9_-]+)$/);
  if (!m) return [];
  try {
    const b64 = m[1].replace(/-/g, "+").replace(/_/g, "/");
    const list = JSON.parse(decodeURIComponent(escape(atob(b64))));
    return Array.isArray(list) ? list.filter((c) => typeof c === "string") : [];
  } catch {
    return [];
  }
}
