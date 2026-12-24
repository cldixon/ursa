// What a post's "Run it yourself" block says, from the use case's own
// usecase.toml (its fields are described in usecases/_template/usecase.toml).
import { parse } from "smol-toml";
import { GITHUB_URL } from "./consts";

interface Source {
	name: string;
	licence: string;
	url?: string;
	/** Where the file came from, when `url` is a mirror. */
	origin?: string;
	git?: string;
	/** A large extra that fetch.py leaves out unless given --dump. */
	dump?: boolean;
}

interface Size {
	what: string;
	/** Where the size's data is; empty when the use case has no such size. */
	data: string;
	machine: string;
}

export interface UseCase {
	slug: string;
	name: string;
	story: string;
	sources: Source[];
	sizes: Record<string, Size | undefined>;
}

export function parseUseCase(toml: string, path: string): UseCase {
	const spec = parse(toml) as unknown as UseCase;
	for (const field of ["slug", "name", "story", "sources", "sizes"] as const) {
		if (!spec[field]) throw new Error(`${path}: no \`${field}\``);
	}
	for (const source of spec.sources) {
		if (!source.name || !source.licence) throw new Error(`${path}: a source needs a \`name\` and a \`licence\``);
	}
	return spec;
}

/**
 * The size to run and its commands: `mid`, the whole data on a laptop, when
 * the use case has one, else the committed sample, which needs no download.
 */
export function runCommands({ slug, sources, sizes }: UseCase) {
	const script = (name: string) => `python3 usecases/${slug}/${name}`;
	if (sizes.mid?.data) {
		const fetch = sources.some((s) => s.dump) ? "fetch.py --dump" : "fetch.py";
		return {
			full: true,
			size: sizes.mid,
			commands: [script(fetch), script("prep.py --size mid"), script("run.py --size mid")],
		};
	}
	return { full: false, size: sizes.sample, commands: [script("run.py --size sample")] };
}

/** The sources, one entry per licence, each source with a link to where it came from. */
export function sourcesByLicence({ sources }: UseCase) {
	const groups = new Map<string, { name: string; href?: string }[]>();
	for (const s of sources) {
		const at = s.origin ?? s.git ?? s.url;
		// A path is a file bundled in this repository.
		const href = !at || /^https?:/.test(at) ? at : `${GITHUB_URL}/blob/main/${at}`;
		groups.set(s.licence, [...(groups.get(s.licence) ?? []), { name: s.name, href }]);
	}
	return [...groups].map(([licence, items]) => ({ licence: linkParts(licence), items }));
}

/**
 * A licence line as text and links. "ODbL 1.0; https://..." is the text linked
 * to the address; an address anywhere else is linked where it stands.
 */
export function linkParts(licence: string): { text: string; href?: string }[] {
	const [, name, url, rest] = licence.match(/^([^;]+); (https?:\/\/\S+?)(\.? .*)?$/) ?? [];
	if (name) return [{ text: name, href: url }, ...(rest ? [{ text: rest }] : [])];
	return licence
		.split(/(https?:\/\/[^\s)]*[^\s).,;])/)
		.filter(Boolean)
		.map((text) => (/^https?:/.test(text) ? { text, href: text } : { text }));
}
