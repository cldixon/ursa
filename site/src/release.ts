// The latest release, never main's development version (0.15.0-dev, say):
// the first released heading in CHANGELOG.md, "## [0.14.0] — 2026-12-01".
// A release adds it in the same change that sets ursa-cli/Cargo.toml's
// version, and tags the commit ursa-cli-v<version>. The landing page's
// version pill and the docs show it.
import changelog from "../../CHANGELOG.md?raw";
import { GITHUB_URL } from "./consts";

const found = changelog.match(/^## \[(\d+\.\d+\.\d+)\] — (\d{4}-\d{2}-\d{2})/m);
if (!found) throw new Error("no released version in CHANGELOG.md");

export const version: string = found[1];
export const releaseUrl = `${GITHUB_URL}/releases/tag/ursa-cli-v${version}`;
/** The release's notes in the docs' Changelog: its heading's anchor, as
 * Starlight slugs "[0.14.0] — 2026-12-01" (#0140--2026-12-01). */
export const releaseNotes = `/docs/changelog/#${version.replaceAll(".", "")}--${found[2]}`;
