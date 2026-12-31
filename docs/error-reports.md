# Error reports

Release builds can send errors and panics to Sentry (`crates/orbit-app/src/error_reports.rs`). Development builds, tests and packages made without `--updater` have no address to send to, and hide the setting.

## What is sent

- Every warning and error that goes through `record_diagnostic`, every panic, and errors that the interface shows on the status line. Each different error is sent once per run, with at most 50 per run and process.
- The last 30 recorded events, the stack addresses, the app version, the process (`app` or `output`), the operating system and the names of the loaded modules.

An error message is never sent as it is. `build.rs` collects the string literals of the source, and a report holds only the literals that the message was made from: `Could not open {}` instead of the file name. A message without a known literal is reported with its event name only. An operating system error keeps its number. The computer name and the folders of the modules are removed.

To make an error recognizable in a report, write its message as a literal or `format!` string in `orbit-host` or `orbit-app`. Text from the translations is not reported.

## Without a connection

Each report is a file in `error-reports/<process>` in the application data folder until Sentry has answered. Waiting reports are tried again at the next start, with every new report, and every ten minutes. At most 50 wait per process; later ones are dropped, and the error is then only in the local log. A report that Sentry refuses is deleted. Turning error reports off deletes the waiting reports at the next attempt.

## Consent

`generalSettings.errorReports` is `null` until the operator answers the question at startup. Reports are sent only when it is `true`. A crash file that the operator agreed to send also leaves while the answer is still `null`. Both processes read `settings.json` before they send, so a change in Settings > General applies at once.

## Crash files (Windows)

A crash in a graphics driver, NDI or other native code, and an interface that does not respond for ten seconds, leave a crash file (minidump) in `crash-reports` in the application data folder (`error_reports/crashes.rs`). A helper process (`--crash-monitor`) writes it, one for the interface and one for the output process. The helper ends with the process it guards. Only the first hang of a run is recorded, also when the interface recovers. At most five files wait.

A crash file holds the stack memory of every thread, which can contain slide text, file names, the Windows user name and sign-in details. It is therefore never sent by itself: at the next start the app shows what the file holds and asks whether to send or delete it. If the previous start failed, a system dialog asks this before the window opens (`updates/recovery.rs`), because the window may never open. The question does not appear while the app keeps running, for example when only the output process crashed. With error reports turned off no file is written, and the waiting files are deleted at the next start.

After the operator agrees, the file goes through the same outbox as the other reports. Sentry reads the stack and drops the file, as long as **Store Minidumps As Attachments** stays off.

## What is not covered

On macOS and Linux, crashes in native code and hangs leave no report. On Windows these leave none: a hang of the output process, and a crash that Windows ends at once without telling the process (fail fast). Crashes in the video libraries that Orbit loads are covered; those of the separate FFmpeg program that it starts for some tasks are not. No report comes from a startup that fails before the reporter is installed (missing Sample Content, a failed transfer of old application data), or one with an unreadable `settings.json`, since the consent is in that file.

## Setup

1. Create a Sentry organization with data storage location **EU**, which cannot be changed later, and a project with platform Rust.
2. In the project's security and privacy settings, turn on **Prevent Storing of IP Addresses**, add the advanced data scrubbing rule `[Remove] [Anything] from [$user.geo.**]` (Sentry otherwise keeps the city it derives from the address), and leave **Store Minidumps As Attachments** off.
3. Set these in the GitHub environment `release`: the variables `PRESENTER_ORBIT_SENTRY_DSN`, `SENTRY_ORG` and `SENTRY_PROJECT`, and the secret `SENTRY_AUTH_TOKEN` (an organization token that may upload debug files).

The release workflow builds the DSN into the executable, keeps the debug symbols out of the packages, and uploads them. Without the variable, releases send nothing.

For access from an AI assistant, connect the Sentry MCP server at `https://mcp.sentry.dev/mcp`.
