---
title: Versioning the docs
description: How the docs of older map2 releases are archived and maintained.
sidebar:
  order: 2
---

The docs are versioned per major release with
[`starlight-versions`](https://starlight-versions.vercel.app/). The pages in
`docs/src/content/docs/` always describe the **latest** release and are served without a prefix
(`/map2/guides/callbacks/`). Older releases are frozen copies in `docs/src/content/docs/<slug>/`,
served under that slug, e.g. the 2.x docs at `/map2/2.x/`. Readers switch between them with the
version picker in the header.

The configuration lives in `docs/astro.config.mjs`:

```js
starlightVersions({
  current: { label: "v3.x (latest)" },
  // newest first
  versions: [{ slug: "2.x", label: "v2.x" }],
  exclude: ["releases/**"],
});
```

## Archiving 3.x when 4.0 docs start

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
   [changelog](/map2/releases/changelog/) page renders.

Minor and patch releases don't get their own version: fix the affected pages in place.

The `tests/python/test_docs_examples.py` suite runs every ` ```python ` block of the current docs.
It skips the archived directories, so add the new slug (`3.x`) to its `SKIP_DIRS` when archiving:
the archived examples are written against an API that is no longer current.

## Fixing archived docs

Archived versions are plain Markdown. Edit the files in `src/content/docs/<slug>/` directly;
they're never regenerated. Links inside them must include the version prefix
(`/map2/2.x/...`).

## Unversioned pages

Pages under `releases/` are excluded from versioning (`exclude: ["releases/**"]`) and always show
the latest content, whichever version the reader is browsing.
