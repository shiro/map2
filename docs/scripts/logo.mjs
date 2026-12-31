// Generates every other form of the logo from src/assets/logo.svg. astro.config.mjs runs this, so both
// `pnpm dev` and `pnpm build` do; the generated files are in .gitignore.
import fs from 'node:fs/promises';
import sharp from 'sharp';

const docs = new URL('../', import.meta.url);
const generated = new URL('src/assets/generated/', docs);
const pub = new URL('public/', docs);

// Catppuccin Latte and Macchiato
const themes = {
	light: { fg: '#4c4f69', accent: '#8839ef', background: '#eff1f5' },
	dark: { fg: '#cad3f5', accent: '#c6a0f6', background: '#24273a' },
};

/** Like String.replace, but fails if logo.svg changed and `from` isn't in it any more. */
function replace(svg, from, to) {
	const out = svg.replace(from, to);
	if (out === svg) throw new Error(`docs/scripts/logo.mjs: logo.svg has no ${from}`);
	return out;
}

/** The logo with the colors of one theme, for images that can't use CSS variables or media queries. */
function recolor(svg, { fg, accent }) {
	svg = replace(svg, /@media[^{]*\{(?:[^{}]*\{[^{}]*\})*\s*\}\n?/, '');
	svg = replace(svg, /var\(--logo-fg,[^)]*\)/g, fg);
	return replace(svg, /var\(--logo-accent,[^)]*\)/g, accent);
}

/** The logo without its margin and with larger letters, so that they are readable at 16 pixels. */
function enlarge(svg) {
	svg = replace(svg, 'viewBox="0 0 256 256"', 'viewBox="16 16 224 224"');
	// scaled from the corners they are in
	svg = replace(svg, 'id="m"', 'id="m" transform="translate(60 62) scale(1.35) translate(-60 -62)"');
	return replace(svg, 'id="two"', 'id="two" transform="translate(196 196) scale(1.45) translate(-196 -196)"');
}

const render = (svg, size) => sharp(Buffer.from(svg), { density: 300 }).resize(size, size).png().toBuffer();

/** Writes a file unless it is up to date, since writing would make the dev server reload. */
async function write(dir, name, data) {
	const file = new URL(name, dir);
	const old = await fs.readFile(file).catch(() => undefined);
	if (!old?.equals(Buffer.from(data))) await fs.writeFile(file, data);
}

export async function generateLogos() {
	const logo = await fs.readFile(new URL('src/assets/logo.svg', docs), 'utf8');
	const icon = enlarge(logo);
	for (const dir of [generated, pub]) await fs.mkdir(dir, { recursive: true });

	for (const [name, theme] of Object.entries(themes)) {
		const svg = recolor(logo, theme);
		await write(generated, `logo-${name}.svg`, svg); // for the site
		await write(pub, `logo-${name}.svg`, svg); // for the README
	}

	// follows light and dark mode; the PNG is for browsers without SVG favicons
	await write(pub, 'favicon.svg', icon);
	await write(pub, 'favicon.png', await render(recolor(icon, themes.light), 32));

	const { background } = themes.light;
	const touch = sharp(await render(recolor(icon, themes.light), 140))
		.extend({ top: 20, bottom: 20, left: 20, right: 20, background })
		.flatten({ background });
	await write(pub, 'apple-touch-icon.png', await touch.png().toBuffer());

	// shown in link previews
	const social = sharp({ create: { width: 1200, height: 630, channels: 3, background: themes.dark.background } })
		.composite([{ input: await render(recolor(logo, themes.dark), 400) }]);
	await write(pub, 'social.png', await social.png().toBuffer());
}
