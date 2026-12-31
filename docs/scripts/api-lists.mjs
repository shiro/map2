// @ts-check
import { fileURLToPath } from 'node:url';

/**
 * Shows the lists of the API reference as rows: the name, type and default on one line, the description
 * below. The pages stay plain Markdown, in the format described under "API reference" in docs/README.md;
 * the styles are in src/styles/api.css.
 */

const LABEL = /^(.* parameters|Parameters|Attributes|Raises|Returns)$/;

const element = (tagName, className, children) => ({
	type: 'element',
	tagName,
	properties: className ? { class: className } : {},
	children,
});
const text = (value) => ({ type: 'text', value });
const isElement = (node, tagName) => node?.type === 'element' && node.tagName === tagName;
const items = (list) => list.children.filter((child) => isElement(child, 'li'));

/** The text of a paragraph that is only a bold label, such as `**Parameters**`. */
function labelOf(node, ctx) {
	if (!isElement(node, 'p') || node.children.length !== 1 || !isElement(node.children[0], 'strong')) return;
	const label = ctx.textContent(node);
	return LABEL.test(label) ? label : undefined;
}

/** Splits the children of `name (type, default value): description`. */
function splitEntry(children) {
	const [name, ...rest] = children;
	if (!isElement(name, 'code')) return;
	const details = [];
	const inDetails = rest[0]?.type === 'text' && rest[0].value.startsWith(' (');
	const end = inDetails ? '):' : ':';
	for (const [i, node] of rest.entries()) {
		const at = node.type === 'text' ? node.value.indexOf(end) : -1;
		if (at < 0) {
			details.push(node);
			continue;
		}
		const before = node.value.slice(0, at);
		if (before) details.push(text(before));
		// starts a line of its own now
		const start = node.value.slice(at + end.length).trimStart();
		const description = [text(start.charAt(0).toUpperCase() + start.slice(1)), ...rest.slice(i + 1)];
		if (inDetails) details[0] = text(details[0].value.slice(2));
		else if (details.length) return;
		return { name, details, description };
	}
}

function entryRows(list, ctx) {
	return items(list).map((item) => {
		const entry = splitEntry(item.children);
		if (!entry) {
			const page = ctx.fileURL && fileURLToPath(ctx.fileURL);
			throw new Error(`${page}: expected "- \`name\` (\`type\`): description", got "${ctx.textContent(item)}"`);
		}
		const [type, ...rest] = entry.details.filter((node) => node.type !== 'text' || node.value);
		const head = [entry.name];
		if (type) head.push(text(' '), element('span', 'api-type', [type]));
		if (rest.length) {
			if (rest[0].type === 'text') rest[0] = text(rest[0].value.replace(/^, /, ''));
			head.push(text(' '), element('span', 'api-default', rest));
		}
		return element('div', '', [element('dt', '', head), element('dd', '', entry.description)]);
	});
}

/** `- Type: ...` and `- Default: ...` below the heading of an option or property. */
function metaRows(list) {
	return items(list).map((item) => {
		const [first, ...rest] = item.children;
		const [label] = first.value.split(':', 1);
		return element('div', '', [
			element('dt', '', [text(label)]),
			element('dd', '', [text(first.value.slice(label.length + 1).trimStart()), ...rest]),
		]);
	});
}

function plugin({ fileURL }) {
	const path = fileURL && fileURLToPath(fileURL);
	if (!path?.includes('/content/docs/reference/')) return;
	return {
		name: 'map2-api-lists',
		element: [
			{
				filter: ['p'],
				visit(node, ctx) {
					if (labelOf(node, ctx)) ctx.setProperty(node, 'class', 'api-label');
				},
			},
			{
				filter: ['ul'],
				visit(node, ctx) {
					const first = items(node)[0]?.children[0];
					if (first?.type === 'text' && first.value.startsWith('Type:')) {
						return element('dl', 'api-meta', metaRows(node));
					}
					const siblings = ctx.parent(node).children.slice(0, ctx.indexOf(node));
					const intro = siblings.filter((sibling) => sibling.type === 'element');
					// an intro sentence may stand between the label and the list
					const label = labelOf(intro.at(-1), ctx) ?? labelOf(intro.at(-2), ctx);
					if (!label || label === 'Returns') return;
					return element('dl', 'api-list', entryRows(node, ctx));
				},
			},
		],
	};
}

/** @returns {import('astro').AstroIntegration} */
export function apiLists() {
	return {
		name: 'map2-api-lists',
		hooks: {
			'astro:config:setup': ({ config }) => {
				/** @type {any} */ (config.markdown.processor).options.hastPlugins.push(plugin);
			},
		},
	};
}
