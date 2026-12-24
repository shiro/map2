# map2 documentation

The docs site (<https://shiro.github.io/map2/>) is built with [Astro](https://astro.build/) +
[Starlight](https://starlight.astro.build/), with older versions kept by
[starlight-versions](https://starlight-versions.vercel.app/). It is a standalone pnpm project.

```bash
cd docs
pnpm install
pnpm dev      # http://localhost:4321/map2/
pnpm build    # static site in docs/dist
```

With Nix: `nix-shell -p nodejs pnpm --run "pnpm install && pnpm dev"`.

## Layout

- `src/content/docs/`: the pages of the latest version (3.x). Sections are directories; the sidebar
  is generated from them (`astro.config.mjs`), ordered by `sidebar.order` in each page's frontmatter.
- `src/content/docs/2.x/`: the frozen 2.x docs (see `releases/versioning-the-docs.md`).
- `src/content/docs/releases/`: unversioned pages (changelog, versioning).
- `src/data/keys.json`: the key table, generated from the Rust key definitions by
  `scripts/gen-key-table.sh`; rendered by `src/components/KeyTable.astro`.

## Code blocks

Every ```` ```python ```` block in the current pages is executed by
`tests/python/test_docs_examples.py` (inside a `map2.testing` session with a fake "My Keyboard" at
`/dev/input/by-id/my-keyboard`, "My Mouse" and "My Gamepad"), so examples must be self-contained and
use the real API. Use ```` ```py ```` for fragments that can't run on their own.

Internal links must include the base: `/map2/guides/devices/`.
