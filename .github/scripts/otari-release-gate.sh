#!/usr/bin/env bash
# Fails unless the SDK version about to be released matches an Otari release.
#
# SDK versions follow Otari releases: Otari vX.Y.Z ships as SDK X.Y.Z, and only
# then. This holds the three facts that have to agree before a release is cut or
# published:
#   1. the version in .release-please-manifest.json (the version release-please
#      proposes in a release PR, or has just released on main or a tag),
#   2. the Otari version stamped into the generated client core by the Otari
#      codegen workflow (the file given as the only argument),
#   3. a published (non-draft) GitHub Release vX.Y.Z on mozilla-ai/otari.
#
# Used as the "Release gate" required check on release PRs and again right
# before publishing. Needs GH_TOKEN; any token that can read public repos works.
#
# Usage: otari-release-gate.sh <spec-version-file>
set -euo pipefail

spec_file="${1:?usage: otari-release-gate.sh <spec-version-file>}"
otari_repo="mozilla-ai/otari"

version="$(jq -r '."." // empty' .release-please-manifest.json)"
spec="$(grep -E '^[^/#]*(SPEC_VERSION|SpecVersion|__spec_version__)' "${spec_file}" \
  | grep -oE '"[^"]*"' | tr -d '"' | head -n1 || true)"

if [ -z "${version}" ]; then
  echo "::error::No version in .release-please-manifest.json."
  exit 1
fi
if [ "${version}" != "${spec}" ]; then
  echo "::error::SDK ${version} would be released, but the client core is generated from Otari ${spec:-an unknown version}. SDK releases only follow Otari releases, so this waits for the next Otari release and its codegen PR."
  exit 1
fi
if ! draft="$(gh release view "v${version}" --repo "${otari_repo}" --json isDraft --jq .isDraft 2>/dev/null)" \
    || [ "${draft}" != "false" ]; then
  echo "::error::${otari_repo} has no published release v${version}, so SDK ${version} cannot be released."
  exit 1
fi
echo "SDK ${version} matches the published Otari release v${version}."
