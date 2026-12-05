// The stylesheets the page imports (xterm.js's), which Vite bundles. The
// shared modules in public/ (/engine-client.js, /graph-pane.js, /examples.js)
// are typed from their sources: tsconfig.json's `paths`.
declare module "*.css";

// The latest release's version, from CHANGELOG.md (vite.config.ts).
declare const __URSA_RELEASE__: string;
