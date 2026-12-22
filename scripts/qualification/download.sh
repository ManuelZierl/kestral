#!/usr/bin/env bash
# Fetch one packaged artifact into ./artifact and check it against the release's
# own SHA256SUMS.txt. Uses TAG, or RUN_ID for an unpublished Release-workflow
# candidate, and exports ARTIFACT, ARTIFACT_SHA256 and ARTIFACT_SOURCE.
set -euo pipefail

pattern="$1"
if [ -n "${RUN_ID:-}" ]; then
  gh run download "$RUN_ID" --repo "$GITHUB_REPOSITORY" --name assembled-release --dir candidate
  source="unpublished candidate from Release workflow run $RUN_ID"
else
  gh release download "$TAG" --repo "$GITHUB_REPOSITORY" --dir candidate --pattern "$pattern" --pattern SHA256SUMS.txt
  source="published GitHub release $TAG"
fi
mapfile -t matches < <(cd candidate && compgen -G "$pattern")
if [ "${#matches[@]}" -ne 1 ]; then
  echo "Expected one artifact matching $pattern; found ${#matches[@]}" >&2
  exit 1
fi
name="${matches[0]}"
(cd candidate && grep -F "  $name" SHA256SUMS.txt | sha256sum --strict --check -)
mkdir -p artifact
mv "candidate/$name" artifact/
{
  echo "ARTIFACT=$name"
  echo "ARTIFACT_SHA256=$(sha256sum "artifact/$name" | cut -d' ' -f1)"
  echo "ARTIFACT_SOURCE=$source"
} >> "$GITHUB_ENV"
