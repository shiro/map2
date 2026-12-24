#!/usr/bin/env bash
# usage: ./release.sh VERSION
#
# Bumps the version in Cargo.toml/Cargo.lock (if needed), commits only those files plus CHANGELOG.md, tags
# the commit and pushes both atomically. CHANGELOG.md must already have a "## [VERSION]" section.
set -euo pipefail

version="${1:-}"
if [ -z "$version" ]; then
    echo "usage: release.sh VERSION" >&2
    exit 1
fi

if ! git diff --quiet || ! git diff --cached --quiet; then
    echo "error: the working tree has uncommitted changes" >&2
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

# the version may already be set (e.g. bumped on the release branch); then tag HEAD as is
if ! git diff --quiet -- Cargo.toml Cargo.lock; then
    git commit Cargo.toml Cargo.lock CHANGELOG.md -m "Release $version" -m "Bump the version to $version."
fi
git tag -a "$version" -m "$version"
git push --atomic origin HEAD "refs/tags/$version"
