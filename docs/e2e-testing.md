# End-to-end testing

Run `npm test` or `npm run test:e2e` for the core operator workflows. `npm run verify` adds lint, formatting, architecture, localization, and compatibility checks. The media and recording workflows require working `ffmpeg` and `ffprobe` on `PATH`. The test script checks both before compiling.

The GPUI scenarios in `crates/orbit-app/src/e2e/` cover:

- Presentation authoring, autosave, and reopening, including edits made while workspace storage is blocked.
- Failed workspace saves preserving committed content, and workspace copies retaining managed media after relocation and repository sync.
- ProPresenter 22 workspace import using a real database fixture.
- Taking, advancing, and clearing slides through a real output child, including rapid takes and live edits.
- Screen activation while workspace writes are blocked, and calibrated layouts reaching real output.
- Managed media import, thumbnail recovery on reopen, and preservation of the outgoing picture during delayed video playback.
- Freeze holding an actual FFmpeg recording on the old picture until program delivery resumes.

The integration scenarios in `crates/orbit-app/tests/output_process.rs` check that a replacement controller can adopt the output process after a crash and that reconnecting preserves the running output and delivers rapid scene updates.

Extend an existing workflow when an assertion protects a critical operator result, such as saved workspace content, an accepted output scene, or recorded frames. Keep standalone scenarios for critical failures that need their own setup. Routine control, menu, and layout checks belong in the showcase or manual acceptance checks. Keep internal unit, component, timing, and Node suites out of this gate.

The suite runs sequentially to avoid desktop and service contention. Scenarios use private data and workspace folders, and shut down their hosts and output children before cleanup. Wait for observable state with a deadline. Rust compilation can still dominate a cold run.

GPUI's test platform supplies input and layout without an OS desktop. Physical displays, hardware audio, NDI, installers, and OS integration require separate acceptance checks. Packaged-app smoke checks remain separate.
