import { docsLoader } from "@astrojs/starlight/loaders";
import { docsSchema } from "@astrojs/starlight/schema";
import type { Loader } from "astro/loaders";
import { glob } from "astro/loaders";
import { z } from "astro/zod";
import { defineCollection } from "astro:content";
import { parsePostPath } from "./posts";

const posts = glob({
	base: "../usecases",
	// `_template` and `_runner` are not use cases.
	pattern: ["*/post*.md", "!_*/**"],
	generateId: ({ entry, data }) => {
		const post = parsePostPath(entry);
		if (!post) throw new Error(`usecases/${entry}: a post is named post.md or post-<name>.md`);
		if (data.usecase !== post.usecase) {
			throw new Error(`usecases/${entry}: \`usecase\` is "${data.usecase}", but the directory is "${post.usecase}"`);
		}
		return post.id;
	},
});

// Whether drafts are built: only with URSA_SITE_DRAFTS=1, which `bun run dev`
// and the pull request previews (site-preview.yml) set. The deploy does not.
const showDrafts = process.env.URSA_SITE_DRAFTS === "1";

// The blog: each use case's post.md, where it is. Every post is checked and
// rendered in every build, so a draft that would not build fails here too, but
// without URSA_SITE_DRAFTS a draft is not put in the collection. That is the
// only gate, and it has to be this early: Astro copies the images of every post
// in a collection to dist/, whether or not a page shows the post.
//
// A post is rendered once and kept while its text is the same, which would keep
// an old table after the report it reads has changed, so start afresh each time.
const postsLoader: Loader = {
	...posts,
	load: (context) => {
		const { store } = context;
		store.clear();
		const set: typeof store.set = (post) => (showDrafts || !post.data.draft ? store.set(post) : false);
		return posts.load({ ...context, store: { ...store, set } });
	},
};

// The fields are described in usecases/_template/post.md.
const postSchema = z
	.object({
		title: z.string().min(1),
		description: z.string().min(1),
		usecase: z.string(),
		draft: z.boolean().default(true),
		date: z.date().optional(),
		tags: z.array(z.string()).default([]),
	})
	.refine((post) => post.draft || post.date, {
		path: ["date"],
		message: "A published post (`draft: false`) needs a `date`, as in `date: 2026-12-31`.",
	});

export const collections = {
	docs: defineCollection({ loader: docsLoader(), schema: docsSchema() }),
	blog: defineCollection({ loader: postsLoader, schema: postSchema }),
};
