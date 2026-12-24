// The blog's posts as the pages use them: in what order, and the use case each
// one is about. Which posts a build has is decided in content.config.ts.
import { type CollectionEntry, getCollection } from "astro:content";
import { parseUseCase } from "./usecase";

export const BLOG_TITLE = "Ursa Blog";
export const BLOG_DESCRIPTION = "Real questions asked of real datasets with Ursa, each one yours to run again.";
export const RSS_URL = "/blog/rss.xml";

export type Post = CollectionEntry<"blog">;

/** The posts this build has (drafts only with URSA_SITE_DRAFTS=1), newest first, then those with no date yet, by title. */
async function sortedPosts(): Promise<Post[]> {
	const posts = await getCollection("blog");
	const time = (post: Post) => post.data.date?.getTime() ?? 0;
	return posts.sort((a, b) => time(b) - time(a) || a.data.title.localeCompare(b.data.title, "en"));
}

// Every page's nav asks, and Astro warns each time a collection is empty, as
// this one is until a post is published: so a build asks once.
let built: Promise<Post[]> | undefined;
export const visiblePosts = () => (import.meta.env.PROD ? (built ??= sortedPosts()) : sortedPosts());

const files = import.meta.glob<string>("../../usecases/*/usecase.toml", {
	query: "?raw",
	import: "default",
	eager: true,
});

/** The use case a post is about, from its usecase.toml. */
export function useCase(slug: string) {
	const path = `usecases/${slug}/usecase.toml`;
	const toml = files[`../../${path}`];
	if (toml === undefined) throw new Error(`no ${path}`);
	return parseUseCase(toml, path);
}
