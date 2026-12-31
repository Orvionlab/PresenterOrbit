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

`generalSettings.errorReports` is `null` until the operator answers the question at startup. Reports are sent only when it is `true`. Both processes read `settings.json` before they send, so a change in Settings > General applies at once.

## What is not covered

Crashes in drivers, FFmpeg or NDI, and hangs, leave no report. Neither does a startup that fails before the reporter is installed (missing Sample Content, a failed transfer of old application data), or one with an unreadable `settings.json`, since the consent is in that file.

## Setup

1. Create a Sentry organization with data storage location **EU**, which cannot be changed later, and a project with platform Rust.
2. In the project's security and privacy settings, turn on **Prevent Storing of IP Addresses**.
3. Set these in the GitHub environment `release`: the variables `PRESENTER_ORBIT_SENTRY_DSN`, `SENTRY_ORG` and `SENTRY_PROJECT`, and the secret `SENTRY_AUTH_TOKEN` (an organization token that may upload debug files).

The release workflow builds the DSN into the executable, keeps the debug symbols out of the packages, and uploads them. Without the variable, releases send nothing.

For access from an AI assistant, connect the Sentry MCP server at `https://mcp.sentry.dev/mcp`.
