# MTG Kernel releases

For a stable source checkout, use a published [software release](https://github.com/mtg-kernel/mtg-kernel/releases?q=kernel-v)
with a `kernel-vYEAR.MONTH.PATCH` tag. The first planned window is **January 5, 2027**.
Until a release passes its checks, `main` is a development checkout. For a specific
experiment or replay, keep using the exact revision and artifacts in its record.

## Calendar

- Merge continuously. Website changes follow their usual deployment process.
- Each Monday review the previous Monday to Sunday in UTC. The
  [Release notes workflow](https://github.com/mtg-kernel/mtg-kernel/actions/workflows/release-notes.yml)
  refreshes both projects' notes on main pushes. Open the latest successful main run
  for the weekly summaries and download `release-notes` for the drafts. Use **Run workflow**
  on `main` to refresh during a quiet week.
- On the first Tuesday of each month the maintainer reviews `kernel.md`.
  Skip a quiet month or hold an unready candidate. Work carries forward from
  the last published stable kernel tag. Spellbench can ship separately.
- Ship urgent fixes as soon as verified. For example, `kernel-v2027.1.0` is a January
  release and `kernel-v2027.1.1` its first patch. Use the next unused patch number.

[Download the shared review calendar](https://raw.githubusercontent.com/jackmaiorino/spellbench/main/docs/release-calendar.ics)
or [generate the notes locally](https://github.com/jackmaiorino/spellbench/blob/main/docs/releases.md#prepare-notes).
Neither the dates nor the notes job publish anything.

## Check and release

1. Choose a reviewed first-parent commit on `main`. Record its full SHA and the
   [CI run](https://github.com/mtg-kernel/mtg-kernel/actions/workflows/ci.yml) for those bytes.
   Require successful applicable checks, including the [catalogs and builds](../README.md#build-variants-and-verification)
   advertised in the release. Keep [scoped checks](CI-SCOPES.md) and existing approval requirements.
2. Follow the [pair check](https://github.com/jackmaiorino/spellbench/blob/main/docs/releases.md#check-a-pair)
   with this kernel commit and a compatible Spellbench commit. Link its receipt and
   both revisions. An older tested Spellbench version can be used while the next
   one is in development. Never imply compatibility with all boards or models.
3. Edit the draft into user-facing notes. Describe rules corrections, newly
   supported cards and formats, measured performance with its workload, interface
   changes, migration steps, limitations and the effect on checkpoints, saved
   games and replays. Include the [build steps](../README.md#getting-started),
   verification links and SHA-256 checksums of any attached downloads.
4. Follow the [publication checklist](https://github.com/jackmaiorino/spellbench/blob/main/docs/releases.md#publish-one-project)
   with `kernel-v` and `kernel.md`. GitHub's **Generate release notes** can group
   PRs by label. Mark incompatible PRs with `breaking-change` and select the
   prior kernel software tag explicitly.

## Separate versions

The software tag names the source snapshot. Cargo crates, the Python client,
environment schemas, trained models, and artifacts such as `viewer-*`, `corpora-*`
and `web-engine-*` keep their own versions. Browser Play uses
[pinned player inputs](../web/play/README.md#runtime). Changing a software tag does
not update those pins, change a benchmark or certify playing strength.
