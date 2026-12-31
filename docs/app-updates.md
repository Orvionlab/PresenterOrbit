# App updates

Release builds check for updates at startup. General settings also offers a manual check and a download/install button, with status, release notes and download progress. Installation is explicit because restarting interrupts presentation outputs. The updater (`crates/orbit-app/src/updates/`) verifies each download against the public signing key embedded in the installed build. Windows starts the NSIS installer with `/P /UPDATE /R`, which shows its progress UI and relaunches the app. macOS and Linux restart after installation (untested).

The default development/build configuration has no endpoint or key. It reports that updates are unconfigured. No invented hosting URL or disposable signing key is shipped.

## When the app does not start

Each start marks `startup.lock` in the application data folder and clears the mark after ten seconds, or when the app quits normally. If the mark is still there at the next start, the app checks for an update first, for at most five seconds, and offers it in a system dialog (`updates/recovery.rs`). This happens before the window opens and before the graphics driver is used. Without a newer version the app starts as usual. If the operator turned the startup check off, the app asks before it checks. The dialogs show no download progress.

If the window opens but the workspace or the host services fail to load, the normal startup check still runs and its dialog appears over the error.

This cannot help when the process ends before the mark is made: a missing system library or missing Sample Content. Those need the installer from the website.

## Configure signed releases

The updater verifies minisign signatures. Use the signing key that matches the public key in the installed app. A new key pair can be generated with `cargo tauri signer generate -w <path>` or `minisign -G`. The packaging script expects the Tauri format, which is the password-protected secret key file encoded as base64.

Keep the private key and its password backed up securely, outside this repository. Keep using the same key for later releases. The `.pub` file is public. Before building, set:

```powershell
$env:PRESENTER_ORBIT_UPDATE_BASE_URL = 'https://updates.example.com'
$env:PRESENTER_ORBIT_UPDATE_PUBLIC_KEY = Get-Content "$env:USERPROFILE/.tauri/presenter-orbit.key.pub" -Raw
$env:TAURI_SIGNING_PRIVATE_KEY = Get-Content "$env:USERPROFILE/.tauri/presenter-orbit.key" -Raw
$env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = 'your-key-password'
$env:PRESENTER_ORBIT_UPDATE_NOTES = 'Release notes for this version'
npm run package:gpui:windows -- --x64 --updater
```

Replace the example URL with the actual public HTTPS hosting base. The URL and public key are embedded at build time; users cannot redirect update checks to another host. `package:gpui:macos` and `package:gpui:linux` accept the same flag; add `--arm64` for ARM builds. macOS and Linux packages must be built on their respective OS. Updater builds require the signing environment; ordinary unsigned builds remain available without `--updater`.

For every release, increase the version in `package.json`, and the workspace version in `Cargo.toml` together (`npm run version` syncs `Cargo.toml` and the lockfile from `package.json`). Build with `--updater`. The packaging script writes `dist/gpui/updates/<platform>-<architecture>/latest.json`, plus the installer/archive and `.sig` under a version subdirectory. Upload the version files first, then publish `latest.json` last. Serve manifests with `Cache-Control: no-cache`; keep version directories immutable. Use the installed NSIS app on Windows, the app bundle on macOS and AppImage on Linux for updates; standalone portable EXEs and Debian package installations are not a supported updater distribution.

Each platform/architecture has its own manifest so publishing a Windows build does not overwrite the macOS or Linux update feed. The client accepts only releases newer than its current semantic version. Network or signature errors are shown in settings and never trigger an installation. Test with two successive signed versions on an installed app before publishing broadly; downloading and installing cannot be validated using an unsigned development run.

Build public releases from the exact tagged source. Link that source on the download page and verify the notices in the packaged artifact for each target. The notices include the pinned crate source archives and Tabler's license. Windows and macOS packages also include FFmpeg's corresponding source, notices and build recipe. Keep those files available for every binary you offer, including binaries served by the update feed.

## GitHub releases and Cloudflare hosting

Push a `v` tag matching the workspace version to run the Presenter Orbit release workflow. It builds Windows x64, macOS Apple Silicon and Intel, and Linux x64. It publishes the installers and portable downloads to GitHub Releases, marks pre-release versions as pre-releases, and publishes signed update artifacts and per-platform manifests to R2. A failed publication can be retried by re-running the failed jobs so it reuses the same packages.

Publication waits for Presenter Orbit CI on the tagged commit and for the Windows portable package to start and stay up for 20 seconds. Windows and Linux CI must pass. A macOS CI failure also blocks publication, but a macOS job that GitHub cancelled because no runner was available only gives a warning. If CI failed or was superseded, re-run it (or start it on the tag when no run exists), then re-run the failed release jobs.

The **Prepare release FFmpeg cache** workflow runs on public main-branch changes to the media recipe, tools, or package.json. Run it manually on main before tagging if the cache is cold (GitHub normally evicts entries after seven days without access). Wait for it to finish for the fastest release. Tags can restore main caches but cannot share caches with other tags. A miss builds from pinned sources. Every package verifies its media tools and corresponding sources, including cache hits.

**Prepare macOS Intel release cache** runs on public main when Rust dependencies, the toolchain, build configuration or package.json change. For a release after a quiet week, run it manually on main and wait for it to finish before tagging. It skips compilation on an exact cache hit and skips preparation if less than 3 GB of the free 10 GB cache allowance remains. The release always builds the application from the tagged source and can compile without a cache.

Release workflow artifacts are retained for three days. This does not affect published GitHub downloads or the update feed. Within that window:

- When GitHub has no macOS runner available for 15 minutes, it cancels the job. A runner can also drop out during a build. When the other jobs have finished, **Retry release without a runner** queues such a job again, up to 12 attempts. Each attempt switches between macOS 15 and macOS 26 runners; packages that are already built are kept. It leaves other failures and manual cancellations alone.
- For transient failures use **Re-run failed jobs** or `gh run rerun RUN_ID --failed`. GitHub also runs dependent jobs, including publication.
- For workflow or publication fixes, keep the original version tag and dispatch the corrected workflow from a branch named `<tag>-publish` with `package_run_id` set to the completed original tag push run. The workflow verifies the tag and run, checks out the original commit for missing packages, and reuses the other signed packages. If all packages exist, only publication is needed. Changes to the tagged application or its build scripts require a new tagged build.

Configure the GitHub environment named `release` with a deployment tag rule for `v*` and a deployment branch rule for `v*-publish` to allow publication retries from a fix branch.

- Variables are `PRESENTER_ORBIT_UPDATE_BASE_URL` (currently `https://presenter-update.orvionlab.com`), `PRESENTER_ORBIT_UPDATE_PUBLIC_KEY` (the `.pub` file contents), `CLOUDFLARE_ACCOUNT_ID`, and `CLOUDFLARE_R2_BUCKET`. [Error reports](error-reports.md) need `PRESENTER_ORBIT_SENTRY_DSN`, `SENTRY_ORG` and `SENTRY_PROJECT`.
- Secrets are `TAURI_SIGNING_PRIVATE_KEY` (the encrypted key file contents), `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`, `CLOUDFLARE_R2_ACCESS_KEY_ID`, `CLOUDFLARE_R2_SECRET_ACCESS_KEY`, and `SENTRY_AUTH_TOKEN` for error reports. Scope the R2 token to Object Read & Write on the release bucket.

The workflow verifies the signing keys match before building. It uploads versioned objects first, checks the public URLs, and publishes the manifests after the GitHub release assets. Existing public versioned objects are immutable. If you installed the first `0.0.1-alpha.1` build, install the replacement from GitHub once to move to the root feed.

For a manual release, build with `--updater`, upload the versioned files from `dist/gpui/updates/` under the configured prefix, then publish each `latest.json` and attach the installers to the GitHub release. Install the first build with the configured updater manually. Windows Authenticode and macOS notarization are separate from updater signing.

The public R2 custom domain serves static JSON and installers over HTTPS. Manifests use `Cache-Control: no-cache`.

Cloudflare R2 has a free allowance, with charges above the allowance; do not assume unlimited free storage or requests. Public production access should use a custom domain rather than the development `r2.dev` endpoint. No Cloudflare account, bucket or deployment is created by these scripts.

References: [Cloudflare Pages limits](https://developers.cloudflare.com/pages/platform/limits/), [R2 pricing](https://developers.cloudflare.com/r2/pricing/), [R2 public buckets](https://developers.cloudflare.com/r2/buckets/public-buckets/).
