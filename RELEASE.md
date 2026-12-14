# Releasing

This SDK releases only when Otari releases: Otari `vX.Y.Z` ships as SDK `X.Y.Z`,
and no SDK version exists that Otari has not released. Releases are automated
with [release-please](https://github.com/googleapis/release-please).

## How a release happens

1. Merge changes to `main` using [Conventional
   Commits](https://www.conventionalcommits.org/) (`feat:`, `fix:`, etc.).
   Merging an ordinary PR does **not** open a release PR; its changes wait for
   the next Otari release.
2. When Otari publishes a release, its codegen workflow opens a regeneration PR
   here that stamps the Otari version into `src/_client/spec_version.rs` and
   carries a `Release-As: X.Y.Z` footer. Once that PR merges, release-please
   opens a single **release PR** for `X.Y.Z` that bumps the version in
   `Cargo.toml` (`[package].version`) and writes `CHANGELOG.md`, including every
   change merged since the last release.
3. The release PR is auto-merged once CI passes. That tags the release and
   creates a GitHub Release.
4. The same workflow run (`.github/workflows/release-please.yml`, gated on
   `release_created`) runs the tests and publishes the crate to crates.io.

## The Otari release gate

Three places enforce "release only when Otari releases", all through
`.github/scripts/otari-release-gate.sh`, which passes only when the version in
`.release-please-manifest.json` equals the Otari version stamped into the
generated core and `mozilla-ai/otari` has published that release:

- `release-please.yml` opens a release PR only when the generated core on `main`
  is from a published Otari release newer than the last SDK release, and only
  queues auto-merge for a release PR whose version matches it.
- `release-gate.yml` runs the **Release gate** check on release PRs. It is a
  required check, so a release PR for any other version cannot be merged by hand
  either.
- The publish job runs the gate again before anything reaches the registry.

## Configuration

- **Registry:** crates.io (`otari`).
- **Auth:** `CARGO_REGISTRY_TOKEN` repository secret.
- **Version file:** `Cargo.toml` `[package].version` (release-please owns it; do
  not edit it by hand). `Cargo.lock` is gitignored, so `cargo publish` runs
  without `--allow-dirty`.

## Prerequisites (one time, repo settings)

- Enable **Settings to Actions: "Allow GitHub Actions to create and approve pull
  requests"** so release-please can open its release PR.
- Store the `CARGO_REGISTRY_TOKEN` secret (a crates.io API token with publish
  rights for the `otari` crate).

## If the publish fails

The release tag and GitHub Release already exist, so re-run the failed
`Publish to crates.io` job from the Actions tab to retry publishing the same
version. Avoid cutting a release by hand; the automated path keeps `Cargo.toml`,
the tag, and the changelog in sync.

See the gateway's [SDK release coordination and compatibility](https://github.com/mozilla-ai/otari/blob/main/docs/sdk-compatibility.md)
for the cross-repo policy, the spec-version model, and the end-to-end flow.
