// The Ursa website: the landing page at / (src/pages/index.astro) and the docs
// at /docs/ (Starlight). Starlight serves only the /docs/ tree: its pages live
// in src/content/docs/docs/, so each one's slug starts with docs/.
import starlight from "@astrojs/starlight";
import { defineConfig } from "astro/config";
import starlightLinksValidator from "starlight-links-validator";
import { palettes } from "ursa-design/tokens.js";
import { ANALYTICS_BEACON } from "./src/consts.ts";

// An Expressive Code theme from the Night palette, after ursa-design's
// --ursa-code-* roles, one per mode. Expressive Code needs literal colours at
// build time (it checks syntax contrast), so it reads them from tokens.js.
function ursaCodeTheme(type) {
	const p = palettes.night;
	const dark = type === "dark";
	const fg = dark ? p.onGround : p.ink;
	return {
		name: `ursa-night-${type}`,
		type,
		colors: {
			"editor.background": dark ? p.panel : p.tile,
			"editor.foreground": fg,
		},
		tokenColors: [
			{ settings: { foreground: fg } },
			{
				scope: ["comment", "punctuation.definition.comment"],
				settings: { foreground: dark ? p.onGroundMuted : p.muted },
			},
			{
				scope: ["string", "punctuation.definition.string"],
				settings: { foreground: dark ? p.accentOnGround : p.accent },
			},
			{
				scope: ["keyword", "storage.type", "storage.modifier"],
				settings: { foreground: fg, fontStyle: "bold" },
			},
			{ scope: ["keyword.operator"], settings: { foreground: fg, fontStyle: "" } },
		],
	};
}

// The topic pages' old URLs, now sections of the one docs page (or the
// function reference). Each builds a static page that redirects.
const redirects = {
	"/docs/installation": "/docs/#install",
	"/docs/quickstart": "/docs/#a-first-query",
	"/docs/guides": "/docs/",
	"/docs/sql/introduction": "/docs/",
	"/docs/sql/statements": "/docs/#define-a-graph",
	"/docs/graphs/property-graphs": "/docs/#define-a-graph",
	"/docs/graphs/algorithms": "/docs/#run-algorithms",
	"/docs/graphs/traversals": "/docs/#run-algorithms",
	"/docs/graphs/pattern-matching": "/docs/#match-patterns",
	"/docs/import-export/files": "/docs/#files-and-object-storage",
	"/docs/import-export/object-storage": "/docs/#files-and-object-storage",
	"/docs/import-export/output": "/docs/#the-shell-and-scripts",
	"/docs/cli/shell": "/docs/#the-shell-and-scripts",
	"/docs/cli/command-line": "/docs/#the-shell-and-scripts",
	"/docs/database/database-file": "/docs/#the-database-file",
	"/docs/database/settings": "/docs/#the-database-file",
	"/docs/duckdb": "/docs/#coming-from-duckdb-or-duckpgq",
	"/docs/duckpgq": "/docs/#coming-from-duckdb-or-duckpgq",
	"/docs/reference/metadata": "/docs/reference/functions/",
};

export default defineConfig({
	site: "https://ursagraph.dev",
	trailingSlash: "always",
	redirects,
	integrations: [
		starlight({
			title: "Ursa Docs",
			description: "Graph analytics in SQL: a SQL engine and a DuckDB-like CLI over Parquet, CSV and JSON.",
			// No favicon for now (there is no logo): Starlight still links
			// /favicon.svg, its default, which 404s until there is one.
			// Cloudflare Web Analytics on every docs page (src/consts.ts).
			head: [
				{
					tag: "script",
					attrs: {
						defer: true,
						src: ANALYTICS_BEACON.src,
						"data-cf-beacon": JSON.stringify({ token: ANALYTICS_BEACON.token }),
					},
				},
			],
			// A broken link between docs pages fails the build.
			plugins: [
				starlightLinksValidator({
					// The landing page is an Astro page, not a Starlight one.
					exclude: ["/"],
				}),
			],
			social: [
				{ icon: "github", label: "GitHub", href: "https://github.com/cldixon/ursa" },
			],
			editLink: {
				baseUrl: "https://github.com/cldixon/ursa/edit/main/site/",
			},
			expressiveCode: {
				// Code in the design system's colours: the surface tile, keywords
				// in the text colour set bold, strings in the accent, comments
				// muted, everything else in the text colour.
				themes: [ursaCodeTheme("dark"), ursaCodeTheme("light")],
				// Plain frames for shell snippets too: no terminal window chrome.
				defaultProps: { frame: "code" },
				styleOverrides: {
					borderRadius: "12px",
					borderWidth: "0px",
					codeFontFamily: "var(--ursa-font-mono)",
					codeFontSize: "0.875rem",
					codeLineHeight: "1.6",
					frames: { frameBoxShadowCssValue: "none" },
				},
			},
			// Geist, Geist Mono, the tokens and the Shell beacon (ursa-design),
			// then the docs' mapping of Starlight onto them.
			customCss: ["ursa-design", "./src/styles/docs.css"],
			components: {
				Header: "./src/components/DocsHeader.astro",
				SiteTitle: "./src/components/SiteTitle.astro",
				MobileMenuFooter: "./src/components/MobileMenuFooter.astro",
				// One-click light/dark toggle in place of the Auto/Light/Dark select.
				ThemeSelect: "./src/components/ThemeToggle.astro",
			},
			// The docs are one page for now (/docs/, index.mdx) and the two
			// generated pages. The topic pages that were here are in drafts/,
			// unpublished; their old URLs redirect (see redirects, above).
			sidebar: [
				{ label: "Documentation", slug: "docs" },
				{ label: "Function reference", slug: "docs/reference/functions" },
				{ label: "Changelog", slug: "docs/changelog" },
			],
		}),
	],
});
