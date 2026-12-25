# Ursa website

The website for Ursa, served at **https://ursagraph.dev**: the
landing page at `/`, the docs at `/docs/` and the blog at `/blog/`, one site, as duckdb.org and
duckdb.org/docs are. It is built with [Astro](https://astro.build) and
[Starlight](https://starlight.astro.build), and served as Cloudflare Workers
static assets, as the web shell (`web/`) is.

The web shell, [Ursa Shell](https://shell.ursagraph.dev), is a
separate app; the site links to it. The site also serves the one-line
installers (see [The installers](#the-installers)).

## Layout

- `src/pages/index.astro`: the landing page, an ordinary Astro page on the
  design system, `ursa-design` (a local dependency, `file:../ursa-design`):
  its Night palette, Geist, the Shell beacon and the halftone sweep
  (`src/styles/landing.css` imports `ursa-design`). It is one screen with no
  scrolling, after the Paper file's Landing page ("AS BUILT · Landing"):
  what Ursa is, the shell and the docs, the install one-liner (PowerShell's
  on Windows) under a title bar naming the version it installs, and the
  licence along the foot. Anything more belongs in the docs. The version is
  the latest release, never main's `-dev` version: the first released
  heading in `CHANGELOG.md`, read at build time (`src/release.ts`). Icons
  are Lucide's (`@lucide/astro`, one import per icon) and, for brands such
  as GitHub, Simple Icons' official paths; no hand-drawn glyphs. bun copies a
  `file:` dependency into `node_modules` rather than linking it: if a change
  to `ursa-design/` does not show, run `bun install` here again.
- `src/content/docs/docs/`: the docs. Starlight serves only this tree: its
  pages are under `docs/` in the collection, so each one's URL starts with
  `/docs/`. `index.mdx` is the home page, `/docs/`, with three cards. The
  docs have five sections: `get-started.mdx`, `sql.md` (SQL and graphs),
  `algorithms.md` with the generated `reference/functions.md`, `files.md`
  (files and storage), and the generated changelog.
- `src/pages/blog/`: the blog's index, its posts' pages and its RSS feed. The
  posts themselves are in `usecases/` (see [The blog](#the-blog)).
- `drafts/docs/`: the topic pages the docs had before the five sections
  (installation, quickstart, graphs, files, the shell, the database file,
  settings, DuckDB and DuckPGQ, result metadata), whole, kept but not
  published. The sections were condensed from them, and they hold the detail
  that did not fit. Starlight does not read this folder; the docs test still
  runs their SQL. Their links point to the old URLs. To bring a page back,
  move it into `src/content/docs/docs/`, add it to the sidebar and remove
  its entry from `redirects` in `astro.config.mjs`.
- `astro.config.mjs`: Starlight's settings, the sidebar (the five
  sections), the redirects from the old topic pages' URLs to the sections,
  and the code blocks' theme.
- `src/release.ts`: the latest release's version, from `CHANGELOG.md`
  (never main's `-dev` version), for the landing page and Get started.
- The docs take their fonts, colours and the Shell beacon from the design
  system, `../ursa-design` (a local dependency); `src/styles/docs.css` maps
  Starlight's colours onto its roles, Night palette only.
- `src/components/`: Starlight's parts the docs replace, and the home
  page's cards. The header's right is the landing page's nav, Blog (once there
  is a post; on the blog, Docs), Shell (the beacon), Console and GitHub, in Starlight's
  SocialIcons slot (`DocsNav.astro`), which is also the phone menu's foot. The docs are dark unless the reader
  chooses light, whatever the system's scheme (`ThemeProvider.astro`); the
  switch is at the foot of the sidebar (`Sidebar.astro`, `ThemeToggle.astro`),
  not in the header.
- `src/styles/`: `docs.css` (the docs' colours and layout), `blog.css` (what
  the blog adds to it) and `landing.css` (the landing page's). They take their
  fonts from `ursa-design`.
- `cloudflare.config.ts`: the Worker, `ursa-site`, static assets only.
  `wrangler.config.ts` is the setting for the asset bundler `cf build` uses
  internally (the assets are `dist/`).

## The docs and the tests

The docs pages here are the only copy of Ursa's docs (the old Zensical site's
`docs/sql/` pages were merged into them and removed). `ursa-cli`'s docs test
checks them:

- `site_docs_run` runs every ```` ```sql ```` block on every page under
  `src/content/docs/` and `drafts/`, and compares its output with the ```` ```text ```` block
  after it. The convention is at the top of `ursa-cli/tests/docs.rs`; in an
  `.mdx` page, skip a block with `{/* skip */}` on the line before it.
- `src/content/docs/docs/reference/functions.md` is generated from
  `SELECT * FROM ursa_functions()`. Do not edit it by hand.
  `function_reference_is_current` checks it; to regenerate it, run from the
  repository root:

  ```sh
  URSA_BLESS=1 cargo test -p ursa-cli --test docs function_reference
  ```

```sh
cargo test -p ursa-cli --test docs     # all the docs checks
```

The Docs workflow (`.github/workflows/docs.yml`, job `sql-examples`) runs
them on every pull request that touches `site/`. `ursa-sql`'s provenance test
also reads the GRAPH_TABLE examples of `graphs/pattern-matching.md`.

A link between docs pages that does not resolve, to a page or a heading,
fails the build (`starlight-links-validator`). Write links as absolute paths
with a trailing slash: `/docs/graphs/algorithms/#weights`.

## The blog

The posts are not in `site/`. Each use case keeps its own, beside the queries
and reports it is about: `usecases/<slug>/post.md` is `/blog/<slug>/`, and a
second post, `post-<name>.md`, is `/blog/<slug>-<name>/`. Directories starting
with `_` are skipped. `usecases/_template/post.md` describes the front matter;
`src/content.config.ts` checks it.

**Drafts.** A post is a draft until its front matter says `draft: false`, and
then it must have a `date`. Drafts are built only with `URSA_SITE_DRAFTS=1`,
which `bun run dev` and the pull request previews set, and the deploy and a
plain `bun run build` do not. A draft is marked Draft and asks search engines
not to index it. Without the variable it has no page, index entry, feed item or
image in `dist/`, but it is still checked, so a draft that would not build fails
every build. While there is no post to show, `/blog/` says so and nothing links
to it.

**Pages.** `src/components/BlogPage.astro` is Starlight's page with no sidebar,
so a post looks like the docs. The theme switch, and on a phone the nav, are at
the page's foot. Each post ends with "Run it yourself" (`RunIt.astro`), made
from the use case's `usecase.toml`: the sample in the Shell, the commands for
the `mid` size (or for the sample, if there is no `mid`), and the data's sources
and licences.

**Markdown.** Posts are plain Markdown, with three additions
(`src/post-markdown.ts`, a plugin for Sätteri, Astro's Markdown processor). A
relative link goes to the other post's page, or to the file on GitHub. HTML
comments are left out of the page. And a `report` block is drawn as a table from
a committed report, so a post's numbers are always a report's:

````
```report
file: reports/2026-12-13-cloud-4cpu-16gb-sample-0.16.0-dev-compare.md
columns: [Question, ursa, networkx, check]
chart: [ursa, networkx]
caption: Seconds, whole process. Karate sample, 4 CPUs.
```
````

Only `file` is needed. `columns` picks and orders the columns, `chart` adds bars
for columns of numbers, and `table: 2` says which table when several in the
report have those columns. The caption always ends with the report's name. A
report, table, column or linked file that is not there fails the build, naming
the post. The parsing is `src/report.ts`; `bun test` tests it. While
`bun run dev` runs, a changed report shows once its post is saved again.

## Build and preview

Needs bun (and Node 22.23 or later, which Astro runs on).

```sh
bun install
bun run dev        # http://localhost:4321, reloading as you edit, blog drafts included
bun run build      # the static site, in dist/
bun run preview    # serve dist/ at http://localhost:4321
bun test           # the blog's report tables and "Run it yourself" commands
```

The Docs workflow (`.github/workflows/docs.yml`, job `site`) runs
`bun test` and `bun run build` on every pull request that touches `site/` or
what the blog reads from `usecases/`.

## Deploy

The site is at https://ursagraph.dev, the Worker `ursa-site` with the custom
domain `ursagraph.dev`. It is also on the account's workers.dev URL,
`https://ursa-site.<account subdomain>.workers.dev`.

**From main:** the Site deploy workflow (`.github/workflows/site-deploy.yml`)
deploys the site on every push to main that touches `site/`, the installers
included, or what the blog reads from `usecases/`, and can be run by hand (Actions > Site deploy > Run workflow). It
builds first, so a site that fails to build (a broken link, say) is never
deployed, and then checks that the live site serves `/`, `/docs/`,
`/install.sh` and `/install.ps1`. It uses the repository's (or the
`production` environment's) `CLOUDFLARE_API_TOKEN` and
`CLOUDFLARE_ACCOUNT_ID` secrets, as the shell's deploy does.

**Pull requests:** the Site preview workflow
(`.github/workflows/site-preview.yml`) gives each pull request that touches
`site/`, `ursa-design/` or the blog's posts its own URL, with the blog's drafts,

```
https://pr-<number>-ursa-site.cl-dixon.workers.dev
```

and posts it in a comment on the PR, updated on every push. It builds the
site and packages `dist/` as the deploy does, then uploads the package as a
new version of `ursa-site` with `cf workers versions create --prebuilt
--preview-alias pr-<number>`. The version is not deployed: it takes no
production traffic, and https://ursagraph.dev keeps serving main until the PR
merges. The workflow checks that the preview serves `/`, `/docs/`, `/blog/` and
`/install.sh`. It runs in the `preview` environment with the same two
secrets; pull requests from forks get no preview (they still get the build
check in `docs.yml`).

**By hand**, with `CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID` set for
the account (or after `bunx cf auth login`):

```sh
bun install
bun run deploy     # astro build, cf-wrangler build, cf deploy --prebuilt
```

`cf build` (which a plain `cf deploy` runs) sees Astro and expects the Astro
Cloudflare adapter's output, which a static site does not have. So the deploy
script packages `dist/` with `cf-wrangler build` (the bundler `cf` delegates
to for static projects; it reads `wrangler.config.ts`) and deploys that with
`cf deploy --prebuilt`, which uploads `dist/` as the static assets of the
Worker `ursa-site` and deploys it. There is no Worker code:
`htmlHandling: "force-trailing-slash"` matches Astro's
`trailingSlash: "always"`, and Starlight's `404.html` answers any other path.

### The custom domain

`domains: ["ursagraph.dev"]` in `cloudflare.config.ts` has every deploy apply
the custom domain (it is already attached; the `ursagraph.dev` zone is on the
same Cloudflare account). The shell's Worker, `ursa-shell`, has
`shell.ursagraph.dev` the same way, in `web/cloudflare.config.ts`.

### The installers

`public/install.sh` and `public/install.ps1` are the one-line installers, and
the only copies of them:

```sh
curl -fsSL https://ursagraph.dev/install.sh | sh
```

```powershell
irm https://ursagraph.dev/install.ps1 | iex
```

`public/_headers` serves them as `text/plain`. `ursa-cli/tests/installers.sh`
tests them against a local copy of a release (CI runs it in the CLI package
workflow). The old URLs, `https://cldixon.github.io/ursa/install.sh` and
`install.ps1`, which 0.13.0's crates.io README shows, still work: the Docs
workflow publishes the same two files to GitHub Pages.
