# Peek MBG Designer in Presenter Orbit

Source: [Peek MBG Designer v0.2.1](https://github.com/daan-audiopeek/Peek-MBG-Designer/tree/ef276ad244cd2e101f0b9f0a79ee727c8f13eed6), © 2026 Daan Suijkerbuijk / Audiopeek.

Presenter Orbit uses the GPL-3.0-or-later option in [LICENSING.md](LICENSING.md). The rendering engine, presets and browser video exporter are upstream sources. See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for the MIT components.

Presenter Orbit modified `js/main.js` on 2026-12-02 to open workspace designs in the browser editor and save the rendered video and editable design back to Orbit Content. The app serves the editor locally when opened from the media bin.

On 2026-12-02, Presenter Orbit also adapted the editor preview and video save recovery in `js/main.js` and enabled hardware encoding preference in `lib/exporter.js`.

Presenter Orbit also added a live save action in `js/main.js`. The workspace stores the editable design and a PNG thumbnail. An embedded playback page runs the bundled engine and sends its frames to the compositor over loopback.
