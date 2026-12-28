#!/usr/bin/env bash
# Run by the `release` job of ci.yml on a push to main, after every other job passed. If the version in Cargo.toml is not
# on crates.io yet, tag this commit v<version> and start release.yml on the tag. Needs GH_TOKEN with contents: write and
# actions: write, and GITHUB_REPOSITORY and GITHUB_SHA.
set -euo pipefail
version="$(sed -n 's/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -n 1)"
cli_version="$(sed -n 's/^version *= *"\(.*\)"/\1/p' ntfskit-cli/Cargo.toml | head -n 1)"
tag="v${version}"

published() {
  local status=0
  bash .github/scripts/crate-published.sh "$1" "$2" || status=$?
  case "${status}" in
    0) return 0 ;;
    1) return 1 ;;
    *) echo "cannot tell whether $1 $2 is published" >&2; exit 1 ;;
  esac
}

if published ntfskit "${version}" && published ntfskit-cli "${cli_version}"; then
  echo "ntfskit ${version} and ntfskit-cli ${cli_version} are published; nothing to release"
  exit 0
fi

refs="$(gh api "repos/${GITHUB_REPOSITORY}/git/matching-refs/tags/${tag}" --jq '.[].ref')"
if ! grep -Fxq "refs/tags/${tag}" <<<"${refs}"; then
  gh api "repos/${GITHUB_REPOSITORY}/git/refs" -f "ref=refs/tags/${tag}" -f "sha=${GITHUB_SHA}" --silent
  echo "created ${tag} at ${GITHUB_SHA}"
fi

# A tag created with the workflow token does not trigger `on: push`, so start the run. Only once per tag: after a failed
# or rejected release, re-run that run.
runs="$(gh run list --repo "${GITHUB_REPOSITORY}" --workflow release.yml --branch "${tag}" --json databaseId --jq length)"
if [ "${runs}" = 0 ]; then
  gh workflow run release.yml --repo "${GITHUB_REPOSITORY}" --ref "${tag}"
  echo "started release.yml on ${tag}"
else
  echo "release.yml already has a run for ${tag}"
fi
