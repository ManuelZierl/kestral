#!/usr/bin/env bash
# Fetch packaged artifacts into ./artifact, one per file name pattern, and check
# them against the release's own SHA256SUMS.txt, which stays in ./candidate.
# Uses TAG, or RUN_ID for an unpublished Release-workflow candidate. Exports
# ARTIFACT and ARTIFACT_SHA256 for the last pattern, and ARTIFACT_SOURCE.
set -euo pipefail

if [ -n "${RUN_ID:-}" ]; then
  gh run download "$RUN_ID" --repo "$GITHUB_REPOSITORY" --name assembled-release --dir candidate
  source="unpublished candidate from Release workflow run $RUN_ID"
else
  patterns=(--pattern SHA256SUMS.txt)
  for pattern in "$@"; do patterns+=(--pattern "$pattern"); done
  gh release download "$TAG" --repo "$GITHUB_REPOSITORY" --dir candidate "${patterns[@]}"
  source="published GitHub release $TAG"
fi
mkdir -p artifact
for pattern in "$@"; do
  mapfile -t matches < <(cd candidate && compgen -G "$pattern")
  if [ "${#matches[@]}" -ne 1 ]; then
    echo "Expected one artifact matching $pattern; found ${#matches[@]}" >&2
    exit 1
  fi
  name="${matches[0]}"
  (cd candidate && grep -F "  $name" SHA256SUMS.txt | sha256sum --strict --check -)
  mv "candidate/$name" artifact/
done
{
  echo "ARTIFACT=$name"
  echo "ARTIFACT_SHA256=$(sha256sum "artifact/$name" | cut -d' ' -f1)"
  echo "ARTIFACT_SOURCE=$source"
} >> "$GITHUB_ENV"
