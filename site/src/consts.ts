/** The Ursa Shell: the `ursa` shell in WebAssembly, a separate app (web/). */
export const SHELL_URL = "https://shell.ursagraph.dev";
/** The shell's guided tour: four steps on the karate club. */
export const TOUR_URL = `${SHELL_URL}/?example=tour`;
/** The hosted Console: `ursa serve`'s page over the engine in the browser, on example data (web/demo/). */
export const CONSOLE_URL = "https://console.ursagraph.dev";
export const GITHUB_URL = "https://github.com/cldixon/ursa";
/** The author, on Bluesky: the landing page's "Made by" credit. */
export const AUTHOR = { handle: "@cldixon.com", url: "https://bsky.app/profile/cldixon.com" };
/** The one-line installers, served by this site from public/. */
export const INSTALL = "curl -fsSL https://ursagraph.dev/install.sh | sh";
export const INSTALL_WINDOWS = "irm https://ursagraph.dev/install.ps1 | iex";
/**
 * Cloudflare Web Analytics, on this site's pages only (the landing page and
 * the docs). Not injected zone-wide: the shell at shell.ursagraph.dev has a
 * Content Security Policy that blocks it, and the free plan can't exclude a
 * host from automatic injection.
 */
export const ANALYTICS_BEACON = {
	src: "https://static.cloudflareinsights.com/beacon.min.js",
	token: "2489db8d241b44be98d2f2f0b6c552c2",
};
