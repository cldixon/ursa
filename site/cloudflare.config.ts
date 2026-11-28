import { defineConfig } from "cf/config";

export default defineConfig({
	worker: {
		name: "ursa-site",
		compatibilityDate: "2026-10-01",
		// No Worker code: the site is static, Astro's build in dist/ (see
		// wrangler.config.ts), served as Workers static assets.
		assets: {
			// Astro writes every page as <path>/index.html and links to <path>/
			// (trailingSlash: "always"), so /docs redirects to /docs/.
			htmlHandling: "force-trailing-slash",
			// Starlight's 404 page, dist/404.html.
			notFoundHandling: "404-page",
		},
		// The site's home: deploys apply the custom domain (already attached in
		// the dashboard, so this keeps it). The workers.dev URL stays as a
		// fallback; uploaded versions also get preview URLs.
		domains: ["ursagraph.dev"],
		workersDev: true,
		previewUrls: true,
	},
});
