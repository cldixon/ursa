import { bindings, defineConfig } from "cf/config";

export default defineConfig({
	worker: {
		name: "ursa-shell",
		compatibilityDate: "2026-10-01",
		// Every request reaches the Worker first: it serves /data/* (the sample
		// datasets) and /engine/*.wasm (the engine) from R2, and hands every
		// other path to the static assets in dist/.
		entrypoint: "./src/index.ts",
		assets: {
			notFoundHandling: "404-page",
			runWorkerFirst: true,
		},
		env: {
			ASSETS: bindings.assets(),
			DATA: bindings.r2({ name: "ursa-graph" }),
			// Page loads, counted by the Worker (src/analytics.ts).
			ANALYTICS: bindings.analyticsEngineDataset({ name: "ursa_shell_views" }),
		},
		// The shell, and the hosted Console (demo/): one Worker, which answers `/`
		// by the host asked for (src/index.ts). Uploaded versions also get preview
		// URLs, where the Console is at /console/.
		domains: ["shell.ursagraph.dev", "console.ursagraph.dev"],
		workersDev: true,
		previewUrls: true,
	},
});
