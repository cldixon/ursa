// What a blog post's Markdown means beyond the docs': a plugin for Sätteri,
// Astro's Markdown processor, registered in astro.config.mjs. It touches only
// usecases/<slug>/post*.md, and does three things there:
//
// - a ```report block becomes a table, from a committed report (report.ts);
// - a relative link, which works on GitHub, works on the site: one to another
//   post goes to its page, one to any other file goes to the file on GitHub;
// - HTML comments (notes between authors) are dropped, not sent to readers.
//
// Whatever can't be resolved throws, which fails the build, naming the post.
import { existsSync, readFileSync } from "node:fs";
import { relative } from "node:path";
import { fileURLToPath } from "node:url";
import type { MdastPluginEntry } from "satteri";
import { parse } from "yaml";
import { GITHUB_URL } from "./consts.ts";
import { parsePostPath, postUrl } from "./posts.ts";
import { parseBlock, renderReport } from "./report.ts";

const repository = new URL("../../", import.meta.url);
const usecases = new URL("usecases/", repository);

const under = (base: URL, file: URL) => relative(fileURLToPath(base), fileURLToPath(file)).replaceAll("\\", "/");
const onGitHub = (file: URL) => `${GITHUB_URL}/blob/main/${under(repository, file)}`;

/** Whether a post is a draft, as content.config.ts has it: unless it says `draft: false`. */
function isDraft(post: URL): boolean {
	const [, frontmatter = ""] = readFileSync(post, "utf8").match(/^---\r?\n([\s\S]*?)\r?\n---/) ?? [];
	return parse(frontmatter)?.draft !== false;
}

/** A relative link's address on the site, or undefined to leave it as it is. */
function resolveLink(url: string, post: URL): string | undefined {
	// An address with a scheme, a path on this site, or a heading on this page.
	if (/^([a-z][a-z0-9+.-]*:|\/|#|$)/i.test(url)) return undefined;
	const target = new URL(url, post);
	const { hash } = target;
	target.hash = "";
	target.search = "";
	if (!existsSync(target)) throw new Error(`the link to ${url} goes to no file`);
	const other = parsePostPath(under(usecases, target));
	if (!other) return onGitHub(target) + hash;
	if (isDraft(target) && !isDraft(post)) {
		throw new Error(`the link to ${url} goes to a draft, which the published site does not have`);
	}
	return postUrl(other.id) + hash;
}

export const postMarkdown: MdastPluginEntry = ({ fileURL }) => {
	if (!fileURL || !parsePostPath(under(usecases, fileURL))) return undefined;
	const post = fileURL;
	const named = <T>(what: string, run: () => T): T => {
		try {
			return run();
		} catch (error) {
			throw new Error(`${under(repository, post)}: ${what}${(error as Error).message}`);
		}
	};
	return {
		name: "ursa-post",
		code(node) {
			if (node.lang !== "report") return;
			return named("```report block: ", () => {
				const block = parseBlock(node.value);
				const file = new URL(block.file, post);
				if (!existsSync(file)) throw new Error(`there is no ${block.file}`);
				return { type: "html", value: renderReport(block, readFileSync(file, "utf8"), onGitHub(file)) };
			});
		},
		link(node, ctx) {
			const url = named("", () => resolveLink(node.url, post));
			if (url) ctx.setProperty(node, "url", url);
		},
		definition(node, ctx) {
			const url = named("", () => resolveLink(node.url, post));
			if (url) ctx.setProperty(node, "url", url);
		},
		html(node, ctx) {
			if (/^\s*<!--(?:(?!-->)[\s\S])*-->\s*$/.test(node.value)) ctx.removeNode(node);
		},
	};
};
