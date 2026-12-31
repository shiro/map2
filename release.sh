#!/usr/bin/env bash
# usage: ./release.sh VERSION
#
# Sets the version in Cargo.toml/Cargo.lock and the release date in CHANGELOG.md, commits those files if they changed,
# tags the commit and pushes both atomically. CHANGELOG.md must already have a "## [VERSION]" section. CI then
# publishes to PyPI, GitHub and the AUR.
#
# Run CI by hand on the commit first, which also checks the credentials: gh workflow run CI.yml
# If a release job fails, use "Re-run failed jobs". "Re-run all jobs" builds different files than those on PyPI.
set -euo pipefail

version="${1:-}"
if [ -z "$version" ]; then
    echo "usage: release.sh VERSION" >&2
    exit 1
fi

if [ -n "$(git status --porcelain)" ]; then
    echo "error: the working tree has uncommitted or untracked files" >&2
    exit 1
fi

if ! grep -q "^## \[$version\]" CHANGELOG.md; then
    echo "error: CHANGELOG.md has no '## [$version]' section" >&2
    exit 1
fi

if git rev-parse -q --verify "refs/tags/$version" >/dev/null; then
    echo "error: tag $version already exists" >&2
    exit 1
fi

# only the [package] version (the first top-level `version =` line)
sed -i -e '0,/^version = ".*"/s//version = "'"$version"'"/' Cargo.toml
cargo update --offline --workspace
sed -i -e "s/^## \[$version\].*/## [$version] - $(date +%F)/" CHANGELOG.md

# the version and date may already be set; then tag HEAD as is
if ! git diff --quiet; then
    git commit Cargo.toml Cargo.lock CHANGELOG.md -m "Release $version" -m "Set the version and the date of the release."
fi
git tag -a "$version" -m "$version"
git push --atomic origin HEAD "refs/tags/$version"
