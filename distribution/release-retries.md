# Release retries and signed inputs

This is a proposed release-only safeguard, not a new installer or updater
protocol. The public tarball manifest, target URLs, stable/preview channels and
installer entry points keep their schemas. Only the existing maintainer/tag/CI
and protected signing/release jobs may publish. Do not run an old workflow's
unconditional uploader against this namespace: a helper cannot constrain a
writer which does not use it. The team must coordinate those old runs before
enabling this change. Nothing here authorizes a release or a bucket policy change.

Non-macOS packaging uses `portable_tar.py`: sorted paths, fixed ownership/mode/mtime
and gzip headers, no AppleDouble/host attributes. This applies after Windows
signing too. Compression can still differ across Python/zlib versions; it is
not a promise that different signed binaries or toolchains have identical bytes.
The Windows archive must retain the checked-in `uninstall.ps1` before verification
and sealing; only Git LF/CRLF conversion is tolerated, not program changes.
The public manifest retains the version-first bytes consumed by released POSIX
installers, while internal batch JSON remains canonical.

The updater publisher verifies all five final tarballs and receipts (including
both Developer ID signing-job receipts). Windows optional Authenticode signing
updates its receipt after the existing signature check. Inputs include the
changelog and installers. Each verified byte sequence is stored read-back-checked
under `app/.release-inputs/<sha256>`, with conditional create-only writes, before
claiming `app/<version>/release-batch.json`. The immutable batch records the
version, source commit, all asset hashes/sizes and signed App executable hashes.
This data persists across Actions retries and artifact expiry; it is not a
seven-day Actions artifact or a run ID that changes on retry. Bucket lifecycle
must retain these objects; this patch does not change that configuration.

Concurrent identical candidates can continue from the same claim. A caller that
observed an absent claim rereads it if another caller has already exposed
versioned assets; only an exact matching claim can explain those objects. A differing
same-version candidate, including a newly timestamped signature, is rejected.
It is never used to replace committed tarballs or paired with an older DMG.
Losing pre-claim candidates may leave unreferenced content-addressed inputs;
automatic deletion/garbage collection is outside this patch. No public pointer
references those objects.

All versioned outputs are create-only or checked byte-for-byte against the
batch. Missing outputs after a partial failure can be completed from the durable
inputs. Every public asset is read back before advancing any pointer. Existing
versioned artifacts without batch provenance stop publication even when their
source tag appears to match. Do not backfill an already released tag, guess
provenance, overwrite an immutable object or delete a claim to recover a retry.

Stable/preview manifests and installer aliases use conditional ETag writes and
semantic version ordering. A late older tag may finish its immutable versioned
objects but cannot roll discoverable paths back. Installers add one comment
after their first line binding the version/source into their bytes, preserving
the shell shebang and PowerShell program. This prevents a content-ETag ABA race
when installer programs are identical across versions. Unknown legacy installer
aliases are left unchanged and block pointer advancement. Both aliases are
checked before a permanent batch claim. Besides a byte-identical
current program, migration accepts only the exact public v0.1.21 shell and
PowerShell SHA-256 digests pinned in `scripts/release_batch.py`, verified against
tag `4e6c8b3b3a146925aeae9069d4c06d328c2c44a1`. The reader snapshots and provenance
are in `scripts/fixtures/release-0.1.21/`. Any other legacy bytes stop before
staging assets or claiming the version. The installer aliases and both
stable/preview pointers are covered by a .21-to-synthetic-next-release test.
Stable and preview can temporarily
point to different complete versions after failure; an exact retry repairs the
lagging pointer, and neither can point to a mixed/partial batch.

DMG jobs wait for successful updater publication; updater publication never
waits for DMG construction or notarization. Each native Mac job fetches its
canonical signed tar/receipt from the batch, verifies the existing Developer ID
requirement and uses the unchanged `mac-dmg` payload comparison/sign/notary
checks. The DMG publisher verifies the input against the committed tar/receipt
and binds image metadata to the batch and signed-input digest. First-writer DMG
reuse is permitted only for that same input. The final pair manifest also binds
the batch. Its base URL must match the updater batch. A failed Intel DMG still
cannot advertise a new complete pair; ARM website behavior remains independent.

For an exact ordinary retry, rerun the existing protected publisher with the
same retained inputs. The ordinary workflow still checks a complete local dist
before Upload. It does not automatically take the recovery path if those local
artifacts have expired; validate that separate recovery procedure explicitly.
A rebuilt same-version batch fails closed. Recovery from
expired local artifacts is explicit: `scripts/publish_app.py resume <version>`
uses only committed durable inputs with the exact `GITHUB_SHA`, existing
`ENDPOINT`/`BUCKET` and existing authorization. This command is for the trusted
release environment after checking the source/claim; it does not accept local
replacement assets and is not an extra publish-capable workflow dispatch.
`scripts/publish_app.py fetch <version> <target> <directory>` only downloads
canonical public inputs after the versioned manifest exists. Neither command
reads credential files itself or changes login/permissions.

Offline regressions use the actual Upload/DMG CLI entry points with an atomic
local fake AWS store. They cover competing OS processes, stale ETags, every
write failing before/after commit, exact resume, missing/corrupt inputs,
legacy provenance, same-version conflicts, older tags and DMG/tar input binding.
Synthetic receipts/DMGs are not real Developer ID signatures or notarization.
The installed AWS CLI's conditional PutObject support, actual R2 read/write and
list access, object retention, CDN caching, five-platform signing and hosted job
timeouts must be validated by the team. There is no unconditional fallback if
conditions are unsupported or permission/network errors occur. No installer,
Homebrew cask or official release has been installed/published by these tests.
