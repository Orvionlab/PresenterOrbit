# Presenter Orbit

Prepare slides, song lyrics and videos for a live event. Show the audience one slide while the presenter sees the next one and a timer on a separate screen.

[Download Presenter Orbit](https://github.com/Orvionlab/PresenterOrbit/releases) · [Import from ProPresenter](#import-from-propresenter) · [Back up your work](#back-up-your-work)

## Get started

On the releases page, open the **Assets** list for the version you want. Choose the installer for your operating system if available. On Windows, you can also extract the portable ZIP and run the app from that folder.

A **workspace** holds your presentations, playlists, media and designs. A **library** is where you keep presentations to reuse. A **playlist** puts them in order for one event.

### Try a short rehearsal

1. Open a workspace or create one. A new workspace includes a default library and sample designs.
2. Choose **File → New Presentation**, give it a name, select a library and click **Create**.
3. Make two slides, such as a welcome message and a closing line. Keep the audience screen off while you practise.
4. Click the first slide to put it live. Use **→** and **←** to move between slides. Press **F2** to clear the slide.

Before the event, check which screen the audience will see and which one faces the presenter. Test a slide and play a video with sound on the equipment you'll use.

## Import from ProPresenter

1. Open **Settings** from the **Presenter Orbit** menu. Check that the selected Orbit workspace is where you want the imported content.
2. Choose **Import ProPresenter** for a ProPresenter 22 workspace or **Import legacy ProPresenter** for an older folder. When browsing, select the whole workspace folder so Orbit can find the media.
3. Review the import report for missing files and unsupported settings. Open a presentation and check that its images and videos play as expected.

Orbit works from its own copy after import. Keep your original workspace until you've checked the result.

<details>
<summary>Exporting back to ProPresenter</summary>

Export copies presentations, with their supported slide layers, arrangements and linked media, and the workspace structure into a new folder. Some actions, effects and settings are left out. Review the export summary first. In ProPresenter, choose **Manage Workspaces → Import Legacy ProPresenter Folder**.

</details>

## Back up your work

Close Orbit and copy the **entire workspace folder**, including `workspace.sqlite3` and the `Media` folder. Copying the database alone leaves your pictures and videos behind.

Screen and audio device choices stay on each computer. When moving a workspace, check both on the new computer before going live.

## For contributors

See [Contributing](CONTRIBUTING.md) for setup, testing and packaging. The [architecture guide](docs/architecture-dataflow.md), [design system](docs/design-system.md) and [Companion and Stream Deck integrations](integrations) cover specific parts of the project.

Presenter Orbit is an independent project. ProPresenter is a product of Renewed Vision. The importer uses [GreyShirtGuy's reference schemas](https://github.com/greyshirtguy/ProPresenter7-Proto).

NDI output and inputs need the separately installed [NDI®](https://ndi.video/) Runtime. NDI® is a registered trademark of Vizrt NDI AB.

### Freesound sign-in

Register Presenter Orbit as a [public Freesound OAuth client](https://freesound.org/apiv2/apply) with the exact redirect URL `http://127.0.0.1:39741/freesound/callback`. Set the build environment variable `FREESOUND_CLIENT_ID` to the public Client ID before running Cargo or packaging the app. Never include a client secret or API key. See the [Freesound API terms](https://freesound.org/docs/api/terms_of_use.html).

The release workflow reads the GitHub Actions variable `FREESOUND_CLIENT_ID` for all platforms. Open Settings → Integrations and sign in through the browser. The app uses PKCE and saves the refresh token in the operating system's credential store for this app data directory. After a restart, opening Integrations or selecting Freesound renews the session and retrieves the username. Signing out removes the saved token. To revoke access, use your Freesound account settings. Builds without a Client ID can still use Lots of Sounds.

## License

Presenter Orbit's source and original sample content are licensed under the GNU General Public License v3.0 only. See [LICENSE](LICENSE) for the full text. An [additional permission](LICENSE-EXCEPTION.md) allows combining Presenter Orbit with the NDI® libraries.
Bundled components retain their licenses. The app and release packages include third-party notices for Rust dependencies and Tabler Icons. The Companion module has [its own MIT license](integrations/companion-orbit/LICENSE). Windows and macOS packages include separate notices and corresponding source for FFmpeg, described in [Bundled FFmpeg](docs/bundled-ffmpeg.md).
