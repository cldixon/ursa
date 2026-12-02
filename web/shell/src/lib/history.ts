// The history of what was typed, kept in this browser (localStorage), and
// where ↑ and ↓ are in it.

const KEY = "ursa-shell-history";

export class History {
  entries: string[] = [];
  /** Where ↑/↓ are: `entries.length` is past the last, at what is being typed. */
  at = 0;
  /** What was being typed when ↑ first left it. */
  private draft = "";

  constructor() {
    try {
      this.entries = JSON.parse(localStorage.getItem(KEY) ?? "[]").filter((h: unknown) => typeof h === "string");
    } catch {}
    this.at = this.entries.length;
  }

  /** Keep `entry` as the latest (once: an earlier copy goes), at most 500. */
  remember(entry: string): void {
    if (!entry.trim()) return;
    this.entries = this.entries.filter((h) => h !== entry);
    this.entries.push(entry);
    this.entries = this.entries.slice(-500);
    this.at = this.entries.length;
    try {
      localStorage.setItem(KEY, JSON.stringify(this.entries));
    } catch {}
  }

  /** Back to what is being typed. */
  reset(): void {
    this.at = this.entries.length;
  }

  /** ↑ from `typed`: the entry before, or null at the first. */
  up(typed: string): string | null {
    if (this.at === 0) return null;
    if (this.at === this.entries.length) this.draft = typed;
    this.at--;
    return this.entries[this.at];
  }

  /** ↓: the entry after, the draft past the last, or null there already. */
  down(): string | null {
    if (this.at >= this.entries.length) return null;
    this.at++;
    return this.at === this.entries.length ? this.draft : this.entries[this.at];
  }
}
