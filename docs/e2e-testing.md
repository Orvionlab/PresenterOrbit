# End-to-end testing

Run `npm run test:e2e` for the five core workflows or `npm run verify` for the full check. The runner checks for FFmpeg on `PATH` before compiling.

| Workflow | What must hold |
| --- | --- |
| Edit and reopen | Rename a presentation and queue two slide additions. The slides appear only after storage is released. After restart, the title, slide order and content survive. |
| Copy a workspace | A rejected save leaves committed data intact. A relocated copy opens with its own usable media. |
| Import ProPresenter media | A video imported from a ProPresenter playlist reaches the preview after reloading the workspace, and the libraries, presentations, and playlists already in the workspace remain. |
| Present live | The output process receives the selected slide, backward and forward changes, and clear while a workspace write is pending. |
| Recover after a crash | A replacement controller can take over the surviving output process with the current scene intact. |

The first four run on GPUI's test platform in `crates/orbit-app/src/e2e/`. The last runs in `crates/orbit-app/tests/output_process.rs`. Its ignored `stand_in_controller` entry starts a subprocess for that scenario. It does not count as a separate workflow.

## Keeping the suite focused

The runner checks for five scenarios before execution. Change that budget only with an explicit request to change the suite's scope. Keep each scenario focused on a single outcome. Checking saved slide order after reopening belongs in the editing workflow. Opening the notes editor to exercise formatting would start another journey.

For feature-specific changes, record a short verification step and expected result in the change summary. Check physical displays, hardware audio, NDI, recording and installers on the relevant equipment. Packaged-app smoke checks run separately.

Tests run sequentially with private settings and temporary workspace folders. Wait for observable state with a deadline and shut down hosts and output children before cleanup.
