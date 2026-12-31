#!/usr/bin/env bash
# usage: ./release.sh VERSION
#
# Sets the version in Cargo.toml/Cargo.lock and the release date in CHANGELOG.md, commits those files if they changed,
# tags the commit and pushes both atomically. CHANGELOG.md must already have a "## [VERSION]" section. CI then
# publishes to PyPI, GitHub and the AUR.
#
# A release candidate (e.g. 3.0.0rc1) uses the notes of 3.0.0, is marked as a prerelease and doesn't go to the AUR.
#
# To fix only the AUR package, change ci/templates/PKGBUILD, push it and run: gh workflow run AUR.yml
#
# Run CI by hand on the commit first, which also checks the credentials: gh workflow run CI.yml
# If a release job fails, use "Re-run failed jobs". "Re-run all jobs" builds different files than those on PyPI.
set -euo pipefail

version="${1:-}"
if [ -z "$version" ]; then
    echo "usage: release.sh VERSION" >&2
    exit 1
fi

if ! [[ $version =~ ^([0-9]+\.[0-9]+\.[0-9]+)(rc[0-9]+)?$ ]]; then
    echo "error: the version must look like 3.0.0 or 3.0.0rc1" >&2
    exit 1
fi
base=${BASH_REMATCH[1]}
rc=${BASH_REMATCH[2]}

if [ -n "$(git status --porcelain)" ]; then
    echo "error: the working tree has uncommitted or untracked files" >&2
    exit 1
fi

if ! grep -q "^## \[$base\]" CHANGELOG.md; then
    echo "error: CHANGELOG.md has no '## [$base]' section" >&2
    exit 1
fi

# the install instructions of a release candidate name its version
if grep -rnE "${base//./\\.}rc[0-9]" README.md docs/src/content/docs | grep -vE "${rc:+$version([^0-9]|\$)|}^$"; then
    echo "error: the docs mention another release candidate" >&2
    exit 1
fi

git fetch -q origin master
if ! git merge-base --is-ancestor FETCH_HEAD HEAD; then
    echo "error: origin/master has commits that HEAD doesn't have" >&2
    exit 1
fi

if git rev-parse -q --verify "refs/tags/$version" >/dev/null; then
    echo "error: tag $version already exists" >&2
    exit 1
fi

# only the [package] version (the first top-level `version =` line)
sed -i -e '0,/^version = ".*"/s//version = "'"$base${rc:+-$rc}"'"/' Cargo.toml
cargo update --offline --workspace
if [ -z "$rc" ]; then
    sed -i -e "s/^## \[$version\].*/## [$version] - $(date +%F)/" CHANGELOG.md
fi

# the version and date may already be set; then tag HEAD as is
if ! git diff --quiet; then
    git commit Cargo.toml Cargo.lock CHANGELOG.md -m "Release $version" -m "Set the version and the date of the release."
fi
git tag -a "$version" -m "$version"
git push --atomic origin HEAD "refs/tags/$version"
