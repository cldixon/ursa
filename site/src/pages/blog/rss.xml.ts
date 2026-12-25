// The blog's feed, /blog/rss.xml: the posts the index shows.
import rss from "@astrojs/rss";
import type { APIRoute } from "astro";
import { BLOG_DESCRIPTION, BLOG_TITLE, visiblePosts } from "../../blog";
import { postUrl } from "../../posts";

export const GET: APIRoute = async ({ site }) =>
	rss({
		title: BLOG_TITLE,
		description: BLOG_DESCRIPTION,
		site: new URL("/blog/", site),
		items: (await visiblePosts()).map(({ id, data }) => ({
			title: data.draft ? `Draft: ${data.title}` : data.title,
			description: data.description,
			link: postUrl(id),
			pubDate: data.date,
			categories: data.tags,
		})),
		customData: "<language>en</language>",
	});
