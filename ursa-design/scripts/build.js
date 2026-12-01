// Writes tokens.css from src/tokens.js: `bun run build`.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { tokensCss } from "../src/css.js";

const out = join(import.meta.dir, "..", "tokens.css");
writeFileSync(out, tokensCss());
console.log(`wrote ${out}`);
