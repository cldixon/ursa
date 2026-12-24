// Where a blog post lives and what its URL is. Posts are not in this
// directory: each use case keeps its own, usecases/<slug>/post.md, and a
// second one is post-<name>.md. No Astro imports, so astro.config.mjs, the
// Markdown plugin and the tests can all use it.

/** A post's path under usecases/: "airlines/post.md", "airlines/post-t100.md". */
const POST = /^([a-z0-9][a-z0-9-]*)\/post(?:-([a-z0-9-]+))?\.md$/;

/** The use case and the post's id (its URL's last part), or undefined if the path is not a post's. */
export function parsePostPath(path: string): { usecase: string; id: string } | undefined {
	const [, usecase, name] = path.match(POST) ?? [];
	if (!usecase) return undefined;
	return { usecase, id: name ? `${usecase}-${name}` : usecase };
}

export const postUrl = (id: string) => `/blog/${id}/`;
