# Presenter Orbit Companion module

This standalone Bitfocus Companion module controls Presenter Orbit through its HTTP API. Enable Network and **Orbit connections** in Orbit under Settings → Remote control and set a password. Configure the Orbit host, port and that password in the Companion connection. The API uses HTTP Basic authentication with the fixed username `presenter-orbit`.

The module reads live state and exact target IDs from `GET /api/v1/status`. It submits commands to `POST /api/v1/command`; queued commands are observed at `GET /api/v1/commands/{requestId}`. It does not retry a command submission after an uncertain network failure.

Actions cover navigation and clears, exact live/library/playlist cues, Audience Looks, macros, timers, props, stage messages/layouts, audience messages, clear groups, media transport, and recording presets. Dynamic target choices refresh with the active workspace. Cue choices retain playlist entry and arrangement occurrence identity.

Feedbacks report connection and live presentation state, current cue, props, timers, audience message, capture state, and output layer visibility. Variables expose the latest workspace, presentation, cue, recording, and connection values. Button presets provide common navigation, clear, and live-state feedback controls.

This independently authored standalone module uses the MIT license required by Bitfocus's module tooling. It communicates with Orbit through HTTP and contains no copied Orbit application implementation. Presenter Orbit itself retains its project license. Run `npm run check` and `npm run package` to validate and build a Companion module package. The package is compatible with Companion's Node 26 runtime.

## Build and install

From the Orbit repository root:

```sh
npm ci --prefix integrations/companion-orbit
npm --prefix integrations/companion-orbit run check
npm run package:companion
```

Import `integrations/companion-orbit/presenter-orbit-0.0.1.tgz` in Companion's
Modules page, then add a Presenter Orbit connection. The built directory
`integrations/companion-orbit/pkg` can also be used as a developer modules path.
The first release is verified with Companion **5.0.7**, module-base **2.1.3**
and the Node 26 runtime on Windows. See [operator help](companion/HELP.md).

`engines` in `package.json` names the Node version that Companion runs the module
with. Bitfocus's build tools (`@companion-module/tools`) officially support only
Node 22.18 and later 22.x releases, so npm warns about them on Node 26. The
package still builds on Node 26 (checked with 26.5.1).

## Installed-host acceptance

The optional acceptance runner operates only on loopback endpoints, a connection
named `Orbit_Test` and the synthetic data folder `.tmp/ctl14/data`. It imports four
virtual buttons into the disposable Companion configuration. It checks actual
cue/navigation, native timer state, the rendered timer button's feedback color,
queued macro completion, incorrect credentials and automatic network recovery.
It uses a local forwarding proxy to inject a network outage; it never retries
command submissions. The runner restores the connection to its direct Orbit
endpoint when it finishes.

1. Build Orbit and create the fixture from the repository root. The script starts
   Orbit once on the private data folder so that Orbit creates its own workspace,
   stops it, and adds a library, a timer and a macro. It replaces an earlier
   fixture and also writes `.tmp/ctl14/password.txt`.

   ```sh
   cargo build -p orbit-app
   node integrations/companion-orbit/acceptance/create-fixture.cjs --app=target/debug/orbit-app.exe
   ```

2. Start Orbit with the command that the script prints. Remote uses port 5194.

3. Start the installed Companion core with its own configuration folder. On
   Windows:

   ```sh
   "C:/Program Files/Companion/resources/node-runtimes/node26/node.exe" "C:/Program Files/Companion/resources/main.js" --config-dir "<repository>/.tmp/ctl14/companion-config" --extra-module-path "<repository>/integrations/companion-orbit/pkg" --admin-address 127.0.0.1 --admin-port 5193
   ```

   Use absolute paths. A new configuration claims connected Stream Decks: unplug
   them, or turn off the surface integrations in this configuration first. Add a
   Presenter Orbit connection named `Orbit_Test`.

4. Run the acceptance:

   ```sh
   node integrations/companion-orbit/acceptance/installed-host.cjs --companion=http://127.0.0.1:5193 --orbit=http://127.0.0.1:5194 --password-file=.tmp/ctl14/password.txt --canvas-module="C:/Program Files/Companion/resources/node_modules/@napi-rs/canvas"
   ```

The canvas argument selects the installed Companion renderer library used to
check the actual button pixel. Stop the two disposable applications after the
test. The test does not require a physical Stream Deck or enable Orbit outputs.
