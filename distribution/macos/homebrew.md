# Homebrew release coordination

The cask is `Casks/h/herdr-app.rb` in [Homebrew/homebrew-cask](https://github.com/Homebrew/homebrew-cask/blob/master/Casks/h/herdr-app.rb), not a Herdr-owned tap. A Herdr app PR cannot change that repository. The existing cask has one ARM checksum/URL and `depends_on arch: :arm64`.

The app release produces notarized `Herdr-macos-aarch64.dmg` and `Herdr-macos-x86_64.dmg` on their native runners. Each successful job publishes its versioned and latest download. ARM also preserves the existing `Herdr.dmg` URLs byte for byte. Neither DMG job blocks tarball/app-update publishing. The DMG-specific `app/dmg/latest.json` advances only after both jobs uploaded their images; it contains a version and per-target immutable URL and SHA256, computed from the final signed/stapled bytes. A failed or incomplete Intel job cannot advertise a complete new DMG release. The old ARM website download can still advance independently.

The DMG publisher uses S3 conditional writes, not cache headers as overwrite protection. Versioned images, the versioned ARM alias and versioned `dmg.json` are create-only. A retry of the same source commit reuses the already committed image bytes, including their original signing timestamps; a different commit or unverified provenance cannot replace them. The retained Actions artifact is updated to those canonical bytes before the finalizer computes checksums. The finalizer also reads back every versioned image/ARM alias before advertising the pair. Its public manifest command refuses missing or older website aliases too: after an alias upload fails, retry the image command before finalizing. Newer aliases are retained when retrying an older release; the manifest's immutable versioned URLs remain authoritative.

The DMG website aliases and `app/dmg/latest.json` use ETag compare-and-swap and semantic version checks. An older tag cannot roll them back, and conflicting same-version bytes are rejected. The first update of an old alias without version metadata verifies its bytes against actual versioned history; if its version cannot be identified, it is left unchanged and publication reports an error. There is no unconditional write fallback. The release credential therefore needs its existing object read/write and bucket-list access, and the installed AWS CLI must support conditional `PutObject`. No token, bucket policy or signing permission is changed by this patch; these prerequisites require validation in the team's release environment.

After the first official pair is available, a separate cask PR should:

1. Use `arch arm: "aarch64", intel: "x86_64"` and the versioned `Herdr-macos-#{arch}.dmg` URL.
2. Supply distinct `sha256 arm:` and `intel:` values from that released pair, verified against downloaded bytes. Never use an ARM checksum for Intel or `:no_check`.
3. Remove `depends_on arch: :arm64` only after both official artifacts are verified. Use architecture blocks for the minimum: `on_arm { depends_on :macos }` keeps ARM's existing lack of an extra minimum above Homebrew's runtime floor; `on_intel { depends_on macos: :ventura }` expresses the Intel package's macOS 13.0 floor. Do not add a top-level Ventura requirement. The [current Cask Cookbook](https://docs.brew.sh/Cask-Cookbook#depends_on-macos) documents these architecture-specific declarations. Recheck them against the actual released artifacts and Homebrew's current DSL/audit at submission time; this is a separate cask proposal, not an external cask change or a claim that older ARM systems were runtime-tested.
4. Change the JSON livecheck URL to `https://releases.herdr.dev/app/dmg/latest.json`, retaining its version lookup. The existing app `latest.json` can advance before notarized DMGs are ready.
5. Preserve `app "Herdr.app"`, the `herdr-app` binary link, existing zap paths and `auto_updates true`. Homebrew normally skips auto-updating casks during upgrades; `brew upgrade --cask --greedy herdr-app` includes them. The app's own updater continues using its architecture-specific tarball manifest.

Future cask version/checksum changes still require Homebrew's normal update process; publishing a Herdr manifest does not itself merge a cask update. Check the cask's current source and [contribution rules](https://github.com/Homebrew/homebrew-cask/blob/master/CONTRIBUTING.md) at submission time. Its required online audit, style and actual install/uninstall validation must pass before submitting; offline DSL and DMG fixtures are not substitutes. Human review and the required AI disclosure apply. Do not submit against an unreleased Intel URL or invent a checksum.

The app maintainer must agree to the extra Intel signing/notarization work and the public URL/manifest contract. Only the existing maintainer/tag/release-environment gates can publish these files; this patch does not add credentials or automate a cross-repository write.

Do not use this patch to backfill the already published 0.1.17 release or replace an existing versioned ARM DMG with unknown provenance. The tarball publisher is inherited from upstream: its Upload step still uses unconditional writes, including app/latest.json and preview/latest.json. It is not protected by the DMG publisher's compare-and-swap rules. Stop if the intended tag already has published objects, if a newer release is current, or if another tag publisher is active. A maintainer must coordinate a new version and resolve overlapping/retry publication before using that existing tarball pipeline; this PR does not claim to repair the platform-wide R2 transaction protocol. Homebrew work starts only after a new official version has a complete verified DMG pair.

A same-commit tag rebuild can produce different signed bytes. On a full retry,
the inherited tar Upload can overwrite the first batch while this DMG publisher
retains its first committed batch. Both manifests can still have valid individual
checksums while tar and DMG contain different App bytes. DMG immutability does not
provide cross-channel batch consistency. Stop a full rebuild/republication once
any object for that tag exists; preserve the original signed tar, receipts,
artifacts and run identity for recovery. Before enabling such retries, the team
must establish one canonical signed App batch shared by both channels and verify
the real release environment. That transaction/recovery policy is separate work;
this patch neither changes tar overwrite semantics nor authorizes a release.
