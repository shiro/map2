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

- `src/content/docs/`: the pages of the latest version (3.x). Sections are directories. The sidebar
  (`astro.config.mjs`) lists the guides by hand, so add a new guide there; the other sections are
  generated, ordered by `sidebar.order` in each page's frontmatter.
- `src/content/docs/2.x/`: the frozen 2.x docs (see [Versions](#versions)).
- `src/content/docs/releases/`: unversioned pages (the changelog).
- `src/assets/logo.svg`: the logo. Its colors are the CSS variables `--logo-fg` and `--logo-accent`, for
  pages that inline it. `scripts/logo.mjs` generates the favicon, the light and dark versions and the PNGs
  from it in every build.
- `src/data/keys.json`: the key table, generated from the Rust key definitions by
  `scripts/gen-key-table.sh`; rendered by `src/components/KeyTable.astro`.

## Code blocks

Every ```` ```python ```` block in the current pages is executed by
`tests/python/test_docs_examples.py` (inside a `map2.testing` session with a fake "My Keyboard" at
`/dev/input/by-id/my-keyboard`, "My Mouse" and "My Gamepad"), so examples must be self-contained and
use the real API. Use ```` ```py ```` for fragments that can't run on their own.

Internal links must include the base: `/map2/guides/devices/`.

## API reference

The heading of a function or method is only its name, so the sidebar stays readable and links to it
(`/map2/reference/mapper/#reset`) survive signature changes. Everything else goes below it, in this order:

1. the full signature in a ```` ```py ```` block, matching `python/map2/__init__.pyi`,
2. what it does,
3. `**Parameters**`: a list of ``- `name` (`type`, default `value`): description``,
4. `**Returns**`, unless it returns `None`,
5. `**Raises**`,
6. an example.

Parts that don't apply are left out.

`scripts/api-lists.mjs` turns the lists below `**Parameters**`, `**Attributes**` and `**Raises**`, and the
`- Type:`/`- Default:` lists of options and properties, into styled rows (`src/styles/api.css`). The build fails
if an entry doesn't have the format above. After changing the script, run `pnpm build --force`, since Astro
keeps the pages it already rendered.

## Versions

The docs are versioned per major release with
[`starlight-versions`](https://starlight-versions.vercel.app/). The pages in
`docs/src/content/docs/` always describe the **latest** release and are served without a prefix
(`/map2/guides/callbacks/`). Older releases are frozen copies in `docs/src/content/docs/<slug>/`,
served under that slug, e.g. the 2.x docs at `/map2/2.x/`. Readers switch between them with the
version picker in the header.

The configuration is in `docs/astro.config.mjs`.

### Archiving 3.x when 4.0 docs start

Do this right **before** changing the pages for 4.0, so the archive captures the 3.x docs as they
are:

1. Add the outgoing version to the **front** of `versions` and relabel the current docs:

   ```js
   starlightVersions({
     current: { label: "v4.x (latest)" },
     versions: [
       { slug: "3.x", label: "v3.x" },
       { slug: "2.x", label: "v2.x" },
     ],
     exclude: ["releases/**"],
   });
   ```

2. Run `pnpm build` (or `pnpm dev`) once in `docs/`. The plugin copies the current pages to
   `src/content/docs/3.x/` and writes `src/content/versions/3.x.json`. Only one new version can be
   added per run.
3. Commit the generated files.
4. Update the unversioned pages for 4.0 and add its release notes to `CHANGELOG.md`, which the
   [changelog](src/content/docs/releases/changelog.mdx) page renders.

Minor and patch releases don't get their own version: fix the affected pages in place.

The `tests/python/test_docs_examples.py` suite runs every ` ```python ` block of the current docs.
It skips the archived directories, so add the new slug (`3.x`) to its `SKIP_DIRS` when archiving:
the archived examples are written against an API that is no longer current.

### Fixing archived docs

Archived versions are plain Markdown. Edit the files in `src/content/docs/<slug>/` directly;
they're never regenerated. Links inside them must include the version prefix
(`/map2/2.x/...`).

### Unversioned pages

Pages under `releases/` are excluded from versioning (`exclude: ["releases/**"]`) and always show
the latest content, whichever version the reader is browsing.
