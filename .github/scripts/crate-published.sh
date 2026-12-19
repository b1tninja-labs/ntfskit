#!/usr/bin/env bash
# Usage: crate-published.sh CRATE VERSION
# Exit 0 if CRATE VERSION is in the crates.io sparse index, 1 if it is not, 2 if the index cannot be read.
# No credentials; a generic User-Agent.
set -u
crate="$1"
version="$2"
case "${#crate}" in
  1) path="1/${crate}" ;;
  2) path="2/${crate}" ;;
  3) path="3/${crate:0:1}/${crate}" ;;
  *) path="${crate:0:2}/${crate:2:2}/${crate}" ;;
esac
body="$(mktemp)"
trap 'rm -f "$body"' EXIT
code="$(curl -sS -A 'release-workflow-check' -o "$body" -w '%{http_code}' --retry 3 "https://index.crates.io/${path}")" || exit 2
case "$code" in
  200) grep -Fq "\"vers\":\"${version}\"" "$body" && exit 0 || exit 1 ;;
  404) exit 1 ;;
  *) echo "crates.io index answered HTTP ${code} for ${crate}" >&2; exit 2 ;;
esac
