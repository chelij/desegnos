# Desegnos {{VERSION}}

Release date: {{YYYY-MM-DD}}

> **Platform & Preview Notice**
> - **AI requires BYOK** (OpenAI, Anthropic, Google, OpenRouter, OpenCode Go, or a local OpenAI-compatible server).
> - **Websites** is the verified release gate; Slide decks, Social images, and App screens are included as early preview.
> - **Linux** and **Windows** packaged smoke-test status: [record exact verified assets for this tag; Windows is unsigned — click **More info → Run anyway** in SmartScreen].
> - **macOS builds are unsigned and untested** — expect Gatekeeper warnings (`xattr -cr /Applications/Desegnos.app`).

## Changes

[Summarize user-visible changes since the previous release; link the relevant changelog section and include the blank-to-website demo clip/screenshots.]

## Downloads and checksums

### Linux
[List the exact AppImage and `.deb` asset names, architectures, and packaged verification performed.]

### Windows (unsigned)
[List the exact Windows installer/archive asset names and packaged verification performed. Note: SmartScreen will warn on unsigned builds — choose **More info → Run anyway**.]

### macOS (unsigned, untested)
[List the exact `aarch64` and `x86_64` macOS asset names. Note: untested on real macOS hardware; run `xattr -cr /Applications/Desegnos.app` before launching.]

Checksums file: [{{CHECKSUMS_FILENAME}}](https://github.com/chelij/desegnos/releases/download/{{TAG}}/{{CHECKSUMS_FILENAME}}). Compare your downloaded package's checksum with its entry before installing.

Installation and first site: [guide at this release](https://github.com/chelij/desegnos/blob/{{TAG}}/docs/INSTALL_AND_FIRST_SITE.md).

## Exact source and license

Desegnos is licensed **MITNC-1.0** (`LicenseRef-MITNC-1.0`, source-available); see [LICENSE at this release](https://github.com/chelij/desegnos/blob/{{TAG}}/LICENSE).

These binaries were built from this exact source:

- Repository: [chelij/desegnos](https://github.com/chelij/desegnos).
- Release tag: [{{TAG}}](https://github.com/chelij/desegnos/tree/{{TAG}}).
- Full commit hash: `{{FULL_COMMIT_HASH}}` ([commit](https://github.com/chelij/desegnos/commit/{{FULL_COMMIT_HASH}})).
- **Source code (tar.gz)**: [archive for {{TAG}}](https://github.com/chelij/desegnos/archive/refs/tags/{{TAG}}.tar.gz).
- **Source code (zip)**: [archive for {{TAG}}](https://github.com/chelij/desegnos/archive/refs/tags/{{TAG}}.zip).

GitHub automatically attaches these **Source code (tar.gz/zip)** downloads to the release. Both contain the source at the tag and commit named above.

[Before publishing, replace every placeholder, confirm the tag resolves to the full commit used for all binaries, and verify the source archive and checksums links.]

## Known limitations

- **Linux:** CEF is bundled for canvas rendering, website import, and export; desktop sessions still need `xdg-desktop-portal` (with a backend) and a running/unlocked Secret Service provider (e.g. GNOME Keyring) for secure API keys.
- **Windows:** Unsigned (SmartScreen prompt on install/launch).
- **macOS:** Unsigned, unnotarized, and **untested** on real macOS hardware.
- **Outputs:** Websites are the verified path; Slide decks, Social images, and App screens ship as early preview.
- **Updates:** **Menu → Check for updates…** checks the release manifest and offers **Download** to open the GitHub Releases page across Linux, Windows, and macOS (`v0.3` is Download-only).
- **External services:** Forms, APIs, and remote assets still require their real backend services; export produces ordinary static HTML/CSS/JS, PDF, PNG, and SVG files.
- [List any release-specific known bugs and state the exact validation performed on this build.]

## Reports

Use [GitHub Issues](https://github.com/chelij/desegnos/issues) for bugs and features. Crash reporting is opt-in: review the scrubbed report and submit the prefilled issue yourself; nothing is sent automatically. Report vulnerabilities through [private vulnerability reporting](https://github.com/chelij/desegnos/security/advisories/new), never a public issue. See [the security policy at this release](https://github.com/chelij/desegnos/blob/{{TAG}}/SECURITY.md).
