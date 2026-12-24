// The Ursa website: the landing page at / (src/pages/index.astro) and the docs
// at /docs/ (Starlight). Starlight serves only the /docs/ tree: its pages live
// in src/content/docs/docs/, so each one's slug starts with docs/. The blog at
// /blog/ is Astro pages (src/pages/blog/) in Starlight's layout.
import { satteri } from "@astrojs/markdown-satteri";
import starlight from "@astrojs/starlight";
import { defineConfig } from "astro/config";
import starlightLinksValidator from "starlight-links-validator";
import { palettes } from "ursa-design/tokens.js";
import { ANALYTICS_BEACON } from "./src/consts.ts";
import { postMarkdown } from "./src/post-markdown.ts";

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

// The old topic pages' URLs, each to the section it was folded into.
const redirects = {
	"/docs/installation": "/docs/get-started/",
	"/docs/quickstart": "/docs/get-started/",
	"/docs/guides": "/docs/get-started/",
	"/docs/sql/introduction": "/docs/get-started/",
	"/docs/cli/shell": "/docs/get-started/",
	"/docs/cli/command-line": "/docs/get-started/",
	"/docs/sql/statements": "/docs/sql/",
	"/docs/graphs/property-graphs": "/docs/sql/",
	"/docs/graphs/pattern-matching": "/docs/sql/",
	"/docs/duckdb": "/docs/sql/",
	"/docs/duckpgq": "/docs/sql/",
	"/docs/graphs/algorithms": "/docs/algorithms/",
	"/docs/graphs/traversals": "/docs/algorithms/",
	"/docs/import-export/files": "/docs/files/",
	"/docs/import-export/object-storage": "/docs/files/",
	"/docs/import-export/output": "/docs/files/",
	"/docs/database/database-file": "/docs/files/",
};

export default defineConfig({
	site: "https://ursagraph.dev",
	trailingSlash: "always",
	redirects,
	// Astro's own Markdown processor, with the blog posts' report tables and
	// links; on any other page the plugin does nothing.
	markdown: { processor: satteri({ mdastPlugins: [postMarkdown] }) },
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
					// The landing page and the blog are Astro pages, not Starlight's.
					exclude: ["/", "/blog/", "/blog/**"],
				}),
			],
			editLink: {
				baseUrl: "https://github.com/cldixon/ursa/edit/main/site/",
			},
			// The blog's posts get what the docs' Markdown has: links on their
			// headings, and asides.
			markdown: { processedDirs: ["../usecases"] },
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
				SiteTitle: "./src/components/SiteTitle.astro",
				// The header's right: the landing page's nav (Shell, GitHub), and
				// the same in the menu's foot on a narrow screen.
				SocialIcons: "./src/components/DocsNav.astro",
				MobileMenuFooter: "./src/components/MobileMenuFooter.astro",
				// Dark unless the reader chose light, with the switch at the foot
				// of the sidebar, not in the header.
				ThemeProvider: "./src/components/ThemeProvider.astro",
				ThemeSelect: "./src/components/NoThemeSelect.astro",
				Sidebar: "./src/components/Sidebar.astro",
			},
			// Five sections for now. The topic pages that were here are folded
			// into them or kept, unpublished, in drafts/; their old URLs
			// redirect (see redirects, above).
			sidebar: [
				{ label: "Get started", slug: "docs/get-started" },
				{ label: "SQL and graphs", slug: "docs/sql" },
				{
					label: "Algorithms",
					items: [
						{ label: "Using algorithms", slug: "docs/algorithms" },
						{ label: "Function reference", slug: "docs/reference/functions" },
					],
				},
				{ label: "Files and storage", slug: "docs/files" },
				{ label: "Changelog", slug: "docs/changelog" },
			],
		}),
	],
});
