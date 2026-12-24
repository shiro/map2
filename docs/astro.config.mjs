// @ts-check
import { defineConfig } from 'astro/config';
import starlight from '@astrojs/starlight';
import starlightVersions from 'starlight-versions';

export default defineConfig({
	site: 'https://shiro.github.io',
	base: '/map2',
	integrations: [
		starlight({
			title: 'map2',
			description: 'Linux input remapping: remap keyboards, mice, gamepads and more with Python scripts.',
			logo: { src: './src/assets/logo.svg' },
			social: [
				{ icon: 'github', label: 'GitHub', href: 'https://github.com/shiro/map2' },
				{ icon: 'discord', label: 'Discord', href: 'https://discord.gg/brKgH43XQN' },
			],
			editLink: { baseUrl: 'https://github.com/shiro/map2/edit/master/docs/' },
			plugins: [
				starlightVersions({
					current: { label: 'v3.x (latest)' },
					// newest first, see src/content/docs/releases/versioning-the-docs.md
					versions: [{ slug: '2.x', label: 'v2.x' }],
					exclude: ['releases/**'],
				}),
			],
			sidebar: [
				{ label: 'Basics', items: [{ autogenerate: { directory: 'basics' } }] },
				{ label: 'Advanced', items: [{ autogenerate: { directory: 'advanced' } }] },
				{ label: 'API', items: [{ autogenerate: { directory: 'api' } }] },
				{ label: 'Examples', items: [{ autogenerate: { directory: 'examples' } }] },
			],
		}),
	],
});
