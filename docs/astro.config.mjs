// @ts-check
import { defineConfig } from 'astro/config';
import starlight from '@astrojs/starlight';
import catppuccin from '@catppuccin/starlight';
import starlightVersions from 'starlight-versions';
import { apiLists } from './scripts/api-lists.mjs';
import { generateLogos } from './scripts/logo.mjs';

await generateLogos();

const codeThemes = { dark: 'catppuccin-macchiato', light: 'catppuccin-latte' };

/**
 * Redirects for pages that moved: each old path is served both as /map2/<old> and /map2/en/<old>
 * (the pre-Starlight site had a language prefix). Example pages kept their names, so only their
 * /en/ form redirects.
 * @param {Record<string, string>} moved old path -> new path (relative to the base)
 */
function oldPages(moved) {
	/** @type {Record<string, string>} */
	const out = {};
	for (const [from, to] of Object.entries(moved)) {
		out[`/${from}`] = `/map2/${to}`;
		out[`/en/${from}`] = `/map2/${to}`;
	}
	for (const page of ['hello-world', 'chords', 'text-mapping', 'wasd-mouse-control', 'keyboard-to-controller']) {
		out[`/en/examples/${page}`] = `/map2/examples/${page}/`;
	}
	return out;
}

export default defineConfig({
	site: 'https://shiro.github.io',
	base: '/map2',
	// the examples pages embed ../examples/*.py and the changelog page ../CHANGELOG.md
	// Starlight's code blocks don't use this, but Astro only renders cached pages again if an option outside
	// of `integrations` changes, and they contain the colors of the code themes.
	markdown: { shikiConfig: { themes: codeThemes } },
	vite: { server: { fs: { allow: ['..'] } } },
	// pages of the 2.x docs and of the old site (/en/...) that moved; also what the version picker
	// links to when switching from a 2.x page to the latest docs
	redirects: oldPages({
		'basics/introduction': '',
		'basics/install': 'getting-started/installation/',
		'basics/getting-started': 'getting-started/first-script/',
		'basics/keys-and-key-sequences': 'guides/keys-and-sequences/',
		'basics/routing': 'guides/routing/',
		'advanced/secure-setup': 'guides/secure-setup/',
		'advanced/autostart': 'guides/autostart/',
		'advanced/migrating-to-3': 'upgrading/from-2x/',
		...Object.fromEntries(
			[
				'map2',
				'reader',
				'device',
				'watcher',
				'mapper',
				'modifier-mapper',
				'chord-mapper',
				'text-mapper',
				'writer',
				'virtual-writer',
				'window',
				'errors',
			].map((page) => [`api/${page}`, `reference/${page}/`]),
		),
	}),
	integrations: [
		apiLists(),
		starlight({
			title: 'map2',
			description: 'Remap keyboards, mice, gamepads and other input devices on Linux using Python.',
			logo: { light: './src/assets/generated/logo-light.svg', dark: './src/assets/generated/logo-dark.svg' },
			customCss: ['./src/styles/api.css'],
			expressiveCode: {
				themes: [codeThemes.dark, codeThemes.light],
				// Styles in the page itself: a stylesheet would be linked in the middle of the page, and code
				// would show up unstyled until it is loaded.
				emitExternalStylesheet: false,
			},
			head: [
				{ tag: 'link', attrs: { rel: 'icon', type: 'image/png', sizes: '32x32', href: '/map2/favicon.png' } },
				{ tag: 'link', attrs: { rel: 'apple-touch-icon', href: '/map2/apple-touch-icon.png' } },
				{ tag: 'meta', attrs: { property: 'og:image', content: 'https://shiro.github.io/map2/social.png' } },
				{ tag: 'meta', attrs: { property: 'og:image:alt', content: 'The map2 logo' } },
			],
			social: [
				{ icon: 'github', label: 'GitHub', href: 'https://github.com/shiro/map2' },
				{ icon: 'discord', label: 'Discord', href: 'https://discord.gg/brKgH43XQN' },
			],
			editLink: { baseUrl: 'https://github.com/shiro/map2/edit/master/docs/' },
			plugins: [
				catppuccin({
					dark: { flavor: 'macchiato', accent: 'mauve' },
					light: { flavor: 'latte', accent: 'mauve' },
				}),
				starlightVersions({
					current: { label: 'v3.x (latest)' },
					// newest first, see "Versions" in docs/README.md
					versions: [{ slug: '2.x', label: 'v2.x' }],
					exclude: ['releases/**'],
				}),
			],
			sidebar: [
				{ label: 'Getting started', items: [{ autogenerate: { directory: 'getting-started' } }] },
				{
					label: 'Guides',
					items: [
						{
							label: 'Basics',
							items: [
								{ slug: 'guides/devices' },
								{ slug: 'guides/keys-and-sequences' },
								{ slug: 'guides/mapping-keys' },
								{ slug: 'guides/callbacks' },
								{ slug: 'guides/writing-output' },
								{ slug: 'guides/routing' },
							],
						},
						{
							label: 'Layers, chords and more',
							items: [
								{ slug: 'guides/modifier-mapper' },
								{ slug: 'guides/virtual-keys' },
								{ slug: 'guides/chords' },
								{ slug: 'guides/text-mapping' },
								{ slug: 'guides/mouse-and-gamepads' },
								{ slug: 'guides/windows' },
							],
						},
						{
							label: 'Running scripts',
							items: [
								{ slug: 'guides/state-and-control' },
								{ slug: 'guides/shutdown' },
								{ slug: 'guides/errors' },
								{ slug: 'guides/testing' },
								{ slug: 'guides/secure-setup' },
								{ slug: 'guides/autostart' },
							],
						},
					],
				},
				{ label: 'Examples', items: [{ autogenerate: { directory: 'examples' } }] },
				{ label: 'Reference', items: [{ autogenerate: { directory: 'reference' } }] },
				{ label: 'Upgrading', items: [{ autogenerate: { directory: 'upgrading' } }] },
				{ label: 'Troubleshooting', slug: 'troubleshooting' },
				{ label: 'Changelog', slug: 'releases/changelog' },
			],
		}),
	],
});
