# ProPresenter import semantic corpus

`workspace-v22.sqlite3` is a synthetic ProPresenter 22 document store.
`generate-v22.mjs` writes it with Node's SQLite module and `loro-crdt` 1.19.1.
Pass the path to the installed package's `nodejs/index.js` to regenerate the
fixture.

The end-to-end workflow for importing ProPresenter media reads
`authentic-thumbnail-position-21.playlist` and `orbit-int12-video.mp4`. The other
files are reference inputs: no automated test reads them. Import them by hand
into a scratch workspace after a change to the importer or exporter.

The six generated inputs below are **synthetic fixtures**, authored against the
vendored `Proto7.16.2` schemas. The additional authentic fixtures are described
separately. The synthetic inputs do not establish real-version compatibility.

Regenerate the checked-in binary inputs and expected manifest from the repository root:

```sh
node tests/fixtures/propresenter/generate.mjs
```

The generator writes protobuf wire fields independently of Orbit's production
encoder. Expected JSON pointers are authored source semantics, not decoder
snapshots. The corpus does not access external files at the synthetic media URLs.

| Input | Semantic coverage |
| --- | --- |
| `layered.pro` | Two separately positioned text objects, primary lyrics, secondary copyright, RTF newline/Unicode, font family/size, cue/source IDs, operator notes. |
| `empty-groups-arrangements.pro` | Cue without a slide action, empty primary text with nonempty copyright, disabled cue, group labels and IDs, selected arrangement, repeated group references in source order. |
| `media.pro` | Image/video layers, URL references, loop transport, foreground video action. |
| `Theme` | Named theme slides, two text regions, dimensions and a blank slide. |
| `unknown-version.pro` | Synthetic application-version 21 header plus unknown field 19000, retaining the same known fields as `layered.pro`. Demonstrates unknown-field tolerance only. It does not model actual ProPresenter 21 output. |
| `truncated.pro` | Incomplete varint, rejected at the decoder boundary. |

`object-fill.stage` and `object-text.stage` are authentic, locally authored ProPresenter Stage.Document fixtures from the owned "Orbit EDT-20 Probe" layout (2026-10-13). They contain only test shapes/text and exact UUID links. The fill fixture compares a rectangular destination with an ellipse source; the text fixture additionally contains an object text link.

`slide-images.stage` contains the two authentic image objects from the locally authored "Orbit DAT-12 Probe" stage layout (2026-10-14), based on ProPresenter's Current + Next Previews preset. Other preset objects and their timer references are excluded. The current-source link has an empty proto message; the next-source link has selector 1.

`output-screen.stage` contains only the authentic Screen Preview ellipse from the owned "Orbit DAT-13 Output Probe" layout (2026-10-16). Its OutputScreen UUID matches the local ProPresenter Workspace screen identity. Other objects are excluded; no personal presentation content is included.

Known import limitations: blank theme `content` remains empty but its `text`
preview is currently synthesized as `Text`. The corpus covers portable semantic
fields, not every action, rich-text run, fill/effect, workspace configuration,
or source-file variant. The original synthetic cases do not compare rendered
output or validate playback.

`authentic-layered-21.pro` was saved by ProPresenter
21.4.2 (352584193) on 2026-10-15. It contains only the owned “Orbit INT-12 Probe”
text, a generated red/green/blue PNG and a four-second silent generated video.
The video overlaps the image, while a template text object and independent
Unicode footer retain separate geometry. The stored media paths use an example
profile name; geometry, style, flags, identities and unknown fields retain the
authentic encoding.

The decoded object list preserves source order. Explicit `themeLayerOrder`
records back-to-front painting, and composition applies that order. The six
synthetic inputs and their existing expected semantic manifest are unchanged.

The desktop comparison of ProPresenter and Orbit is summarized in the INT-12 row
of `docs/propresenter-parity.md`.

`authentic-web-fill-21.pro` contains a Web object inserted and saved with the
native Web tool and Shape inspector in ProPresenter 21.4.2 on 2026-10-19. The
presentation started as the owned INT-15 portable-text seed; the web object,
its identity, geometry and URL were authored by ProPresenter. The local URL
serves only generated test shapes.

`authentic-paragraphs-21.pro` is an unmodified ProPresenter 21.4.2 (352584193) presentation authored by the operator on 2026-10-24 in the owned `Orbit EDT-12 Paragraph Probe` test. Its first slide contains eight logical paragraphs: two plain text lines, an empty paragraph, two bulleted lines, another empty paragraph, and two bold lines. Two more slides are empty. The native RTF uses a real list table/override and per-paragraph list membership, spacing and indentation controls. It does not represent every rich-text source variant.

`authentic-build-in.pro` is an unchanged, locally authored copy of the owned `Orbit EDT-12 Paragraph Probe 2` test presentation captured on 2026-10-26 after the operator added a Fade build-in. It confirms that `Slide.element_build_order` contains build UUIDs rather than graphics-element UUIDs; the importer derives the first on-click visibility step from that order. It does not establish build-out or delivery/reveal index semantics.

`authentic-build-reveal.pro` is the operator-authored continuation of the paragraph-test copy in ProPresenter 21.4.2: By Bullet delivery, five ChildBuild rows, Fade Build In and Build Out. This source establishes zero-origin paragraph reveal ordering only.

`authentic-build-underline.pro` is the next operator-authored snapshot of that copy, with one underlined word and By Underline delivery. Build In shows ordinary text, ChildBuild index 0 reveals the word, and Build Out follows.

`authentic-scroller-*.pro` are seven unchanged ProPresenter 21.4.2 (352584193) captures from the owned INT-16 scroller calibration presentation, recorded on 2026-10-27. The probes establish speed values 0, 25, 50 and 100; horizontal and vertical repeat-distance fractions against the actual text-object bounds; and vertical feather fractions against slide width.

`authentic-gradient-*.pro` are three unchanged ProPresenter 21.4.2 (352584193) captures from the owned INT-16 text-gradient calibration probe, recorded on 2026-10-28. The two-stop UI gradient omits both stop positions and midpoint fields; those two stops represent the endpoints with the default midpoint. ProPresenter angle 90 maps to Orbit angle 0, preserving the observed red-bottom-to-cyan-top direction. Enabling Use object bounds sets the fill-level bounds flag; Orbit maps the flag to `textGradientUseObjectBounds` and emits `true` when the Orbit key is absent to preserve the current renderer default.

`authentic-audio-gain-*.playlist` are three ProPresenter 21.4.2 (352584193) PlaylistDocument captures from the owned INT-16 audio-channel gain probe, recorded on 2026-10-28. Each references the same generated silent WAV through a path with an example profile name. `Media.Audio.Channel.volume` field 3 stores direct dB values. An omitted field represents 0 dB. The separate `Media.AudioProperties.volume` master field stores linear gain.

`authentic-thumbnail-position-21.playlist` is a ProPresenter 21.4.2 `Playlists/Media` capture recorded on 2026-10-28 after setting a 40.9 s video's custom thumbnail at 23.4 s, reduced to that one video with the user name in its path neutralized. `Media.VideoProperties.thumbnail_position` stores 23.4, so the field is in seconds; ProPresenter stores -1 for an unset thumbnail.
