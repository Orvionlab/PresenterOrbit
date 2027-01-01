# Workspace collaboration

## Connect a team

Use **Settings > Collaborate** on both computers. The page shows the active workspace, its sharing status and connections. It also lists Presenter Orbit computers on the local network that have Orbit connections enabled with a password under Remote control. The list refreshes automatically while the page is open. It is informational: connecting still requires an invitation. **Name of this computer** is the name others see; it starts as the operating system's computer name and is separate from the Remote control network name. Closing that window leaves the session running. The original sharing computer maintains a separate iroh connection to each invited computer. It must have this workspace open to pass changes between participants. Each participant works on a local copy. There is no always-on cloud workspace.

1. Choose **Share workspace**, then a role and duration for the invited computer. All roles receive the shared content. An editor can publish all shared sections. Libraries and presentations includes library organization and slide text. Playlists only can publish playlist edits. Receive only cannot publish edits. Choose until disconnected, one hour, 24 hours or until revoked. Each invitation is single-use and expires after five minutes.
2. Choose **No relay** for computers on the same network. For computers on different networks choose **Public test relay**, or choose **Own relay** and enter the HTTPS address of a self-hosted iroh relay. The invitation carries this choice, so the other person does not set it. Orbit resolves relay names through the operating system, so relays keep working with a VPN. Relay traffic is encrypted. The relay does not store a workspace for later retrieval.
3. Make up a password of at least four characters for this person, choose **Create invitation**, and tell a trusted collaborator the nine-digit code and the password, preferably through different channels. The code is valid for five minutes, for one person, and closes after five wrong codes or passwords. If the code cannot be used, copy the long invitation instead and send it privately. It contains connection addresses and a single-use secret, and also needs the password. The password is not saved; a remembered computer reconnects with its own key.
4. On the other machine choose **Join workspace**, enter the code or paste the long invitation, enter the password and choose **Connect**. This creates a separate managed workspace, validates and copies referenced media, then opens it. Opening a workspace changes the active presentation environment. Join before going on air.
5. Repeat the invitation process on the original computer for each additional participant. Each invitation has its own code and password, and each connection its own identity, role, status and access duration. For remembered connections the owner can change a role or revoke one computer while the others stay connected. A role change reconnects that computer. The recipient can forget the connection locally.
6. Double-click the same slide text object on two or more computers with editing permission to join the shared editor. The first editor provides the initial text. Cursors and selections use the participants' display names. Live Edit is disabled while editing shared text. If local drafts differ, resolve the changes before reopening the object. Playback and audience output remain under local operator control.

## LAN and Tailscale without an iroh server

Connect both computers to the same LAN or bring up Tailscale before creating the invitation. Choose **No relay** when sharing. Orbit includes the sharing computer's endpoint ID and interface addresses in the invitation. The ID is generated locally. Sharing in this mode uses neither an iroh relay nor a public iroh address lookup service. Joining with a code also asks iroh's address service, because the code does not say where the other computer is. Paste the long invitation to avoid that.

## How the code works

The first four digits are a public meeting point. Both computers derive the same temporary iroh endpoint from them, which the sharing computer announces with mDNS (`_orbit-join._udp`) and, when a relay is chosen, through iroh's public address service. The last five digits and the password together are the secret. SPAKE2, bound to the TLS session, proves them without revealing them, and only then does the sharing computer hand over the long invitation. An observer cannot test guesses offline. The meeting point closes with the invitation.

The invitation must include an address reachable from the joining computer. Check that the firewall and network policy allow UDP to Orbit. If the sharing computer joined the network after creating the invitation, make a fresh invitation. Tailscale can use its own relay when a direct route is unavailable.

## Start your own team

Only the owner of a workspace can invite others. In a copy that was joined through an invitation, sharing is unavailable and the host refuses new invitations. Make an independent copy to start your own team.

Save any open edits, then choose **Create my own workspace** in Settings > Collaborate. Enter a unique name and choose **Create and open**. The app copies the local database and managed media into a workspace with a new ID. Invitations, device keys, roles and the original sync checkpoint stay with the source. Use **Share workspace** in the new workspace to invite your own editors. Changes in either workspace stay separate.

Opening the copy switches the active workspace and ends session-only access. Reopen the original workspace to resume a remembered connection. For session-only access, request another invitation and reconnect the original copy.

## Device access

Timed and permanent grants reconnect automatically when the corresponding workspace is active on both machines. Expiration uses the original deadline, including time spent offline. Direct reconnection depends on the saved address and port remaining reachable. If network addresses change, forget the connection, revoke the old grant and pair the existing copy again. A relay can help participants on separate networks. Session-only invitations require fresh pairing after disconnection.

Each remembered link stores a private iroh key, peer identity, network details and grant in the local application data directory under `Collaboration/Devices/<workspace ID>`. The files rely on user-profile permissions and are not encrypted with an OS keychain. Keep them private and exclude them from workspace sharing. Revocation stops future synchronization. It cannot remove a downloaded copy, prevent local editing or undo previous transfers.

## Offline changes and conflicts

For manual reconnection, make a fresh invitation on the original computer. Open the existing local copy on the second computer and choose **Reconnect this copy**, then paste the invitation. Orbit verifies the origin workspace ID and compares both versions to the last received state. If disconnected before the initial checkpoint was saved, create a new copy. No background cloud service is required. Both peers must be online together to exchange changes.

Independent object fields and records with distinct IDs merge automatically. A competing edit, deletion versus edit, or incompatible order can pause synchronization. In Settings > Collaborate choose the local or remote version for the conflicting changes. Disconnect to keep both copies separate. Check the two versions before choosing. A selection applies to all contested fields in the incoming batch. Live text uses relative cursor positions and per-peer undo. Concurrent changes to the same formatting mark are resolved as a unit. Offline text changes to the same field can require a conflict decision.

## Data boundary

The host serializes the shared library, presentations, playlists, themes, managed media, controls, layouts, presets, plans, schedules, stage assignments, tickers, logical audio inputs and screens, groups, labels, key mappings, trigger bindings and CCLI template. It excludes smart libraries and their scanned rows. Import a file referenced directly inside a smart folder into managed media before sharing. Machine settings, capture hardware, communication devices, recording destinations, local credentials, runtime state and output commands are outside the protocol. Only collaborate with trusted people. Shared authored content can contain URLs, actions and private data.

Each connection has an iroh endpoint and bounded message queues. Database writes use the active workspace lock and recheck the revision before installing a merged snapshot. Only changed top-level sections travel after bootstrap. Assets are requested by fingerprint, streamed in bounded frames and checked against their length and SHA-256 digest before installation. The local checkpoint in the application data directory is keyed by local workspace ID. It contains the last shared document, not media bytes or credentials. Removing access cannot erase existing local copies.

## Manual verification

Use three separate scratch data directories and a different invitation for each guest. Check a workspace with managed video, a smart folder and a slide containing formatted Unicode text. Verify the initial copy, a change in each direction and local-only smart content. Verify changes from one guest reach the other. Type simultaneously in the same object and undo on one side. Change one guest to a playlist role and verify that a local library edit cannot propagate. Revoke that guest and confirm that the other still synchronizes. Check that the audience scene does not change until the operator explicitly presents. Disconnect, edit different records offline and reconnect the same copy. Repeat with conflicting changes. Check that a receive-only connection cannot publish edits and a consumed invitation cannot be reused.
