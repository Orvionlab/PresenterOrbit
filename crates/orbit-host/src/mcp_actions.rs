use serde_json::{json, Map, Value};

pub struct Action {
    pub name: String,
    pub description: &'static str,
    pub access: Access,
    pub schema: Value,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Catalog,
    Status,
    Edit,
    Configure,
    Live,
    LiveResult,
}

impl Access {
    pub fn label(self) -> &'static str {
        match self {
            Self::Catalog => "Read workspace catalog",
            Self::Status => "Read live status",
            Self::Edit => "Edit workspace content",
            Self::Configure => "Configure audio and video outputs",
            Self::Live | Self::LiveResult => "Control live playback",
        }
    }

    pub fn is_read(self) -> bool {
        matches!(self, Self::Catalog | Self::Status | Self::LiveResult)
    }
}

impl Action {
    pub fn describe(&self) -> Value {
        json!({
            "action":self.name, "description":self.description,
            "permission":self.access.label(), "inputSchema":self.schema
        })
    }

    pub(crate) fn validate(&self, arguments: &Value) -> Result<(), String> {
        let arguments = arguments
            .as_object()
            .ok_or("Action parameters must be an object.")?;
        let properties = &self.schema["properties"];
        for key in self.schema["required"].as_array().into_iter().flatten() {
            if key.as_str().is_some_and(|key| !arguments.contains_key(key)) {
                return Err(format!("Missing required parameter {key}."));
            }
        }
        for (key, value) in arguments {
            let rule = properties
                .get(key)
                .ok_or_else(|| format!("Unknown parameter {key}."))?;
            let valid = match rule["type"].as_str() {
                Some("string") => value
                    .as_str()
                    .is_some_and(|text| rule["minLength"].is_null() || !text.trim().is_empty()),
                Some("integer") => value.as_u64().is_some_and(|number| {
                    number >= rule["minimum"].as_u64().unwrap_or(0)
                        && number <= rule["maximum"].as_u64().unwrap_or(u64::MAX)
                }),
                Some("number") => value.as_f64().is_some_and(|number| {
                    rule["minimum"].as_f64().is_none_or(|min| number >= min)
                        && rule["maximum"].as_f64().is_none_or(|max| number <= max)
                }),
                Some("object") => value.is_object(),
                Some("array") => value.is_array(),
                _ => false,
            };
            if !valid
                || rule["enum"]
                    .as_array()
                    .is_some_and(|options| !options.contains(value))
            {
                return Err(format!("Invalid parameter {key}."));
            }
        }
        Ok(())
    }
}

pub const COLLECTIONS: &[(&str, &str, &str)] = &[
    ("macro", "macros", "Macros"),
    ("macro_collection", "macroCollections", "Macro collections"),
    ("prop", "props", "Props"),
    ("message", "messages", "Messages"),
    ("theme", "themes", "Themes"),
    ("media", "media", "Media assets including music"),
    ("motion_background", "media", "Native moving backgrounds, including video and still renders. Use media.rename, media.delete or media.trigger with the same ID."),
    (
        "media_library",
        "mediaLibraries",
        "Graphics and audio playlists and folders",
    ),
    ("timer", "countdownTimers", "Countdown timers"),
    ("ticker", "tickers", "Ticker definitions"),
    ("recording", "recordingPresets", "Recording presets"),
    ("clear_group", "clearGroups", "Clear groups"),
    ("presentation", "library", "Presentations"),
    ("playlist", "playlist", "Presentation playlists and folders"),
    ("look", "audienceLooks", "Audience Looks"),
    ("mask", "masks", "Masks available to Audience Looks"),
    (
        "stage_layout",
        "stageLayouts",
        "Stage layouts available for screen assignments",
    ),
    ("audio_input", "audioInputs", "Configured audio inputs"),
    (
        "video_input",
        "videoInputs",
        "Configured camera and NDI inputs",
    ),
];

pub fn actions() -> Vec<Action> {
    use Access::{Catalog, Edit, Live};
    let text = json!({"type":"string"});
    let id = json!({"type":"string","minLength":1});
    let integer = json!({"type":"integer","minimum":0});
    let mut actions = Vec::new();
    let mut add = |name: &str,
                   access: Access,
                   description,
                   required: &[(&str, &Value)],
                   optional: &[(&str, &Value)]| {
        let properties = required
            .iter()
            .chain(optional)
            .map(|(key, value)| (key.to_string(), (*value).clone()))
            .collect::<Map<_, _>>();
        let mut keys = required.iter().map(|(key, _)| *key).collect::<Vec<_>>();
        let mut properties = properties;
        if !access.is_read() {
            properties.insert("workspaceId".into(), json!({"type":"string","minLength":1,"description":"From an indexed list or get result."}));
            keys.push("workspaceId");
        }
        if access == Edit {
            properties.insert("revision".into(), json!({"type":"integer","minimum":0,"description":"Workspace revision from the indexed read used to prepare the edit, or from the answer to your previous edit. Never guess the next number. Send single edits one after another, or use edit.batch."}));
            keys.push("revision");
        }
        actions.push(Action {
            name: name.into(), description, access,
            schema: json!({"type":"object","additionalProperties":false,"required":keys,"properties":properties}),
        });
    };
    add(
        "edit.batch",
        Edit,
        "Run 1 to 50 workspace edits in one call, also across presentations. Prefer this for more than one edit. Orbit passes the revision from edit to edit. All edits are checked first, then saved in order until one fails. When completed is false, earlier edits are saved: fix the failed edit and send it and the rest with the returned revision. Keep a call under 60 KB.",
        &[(
            "edits",
            &json!({"type":"array","minItems":1,"maxItems":50,"items":{
                "type":"object","additionalProperties":false,"required":["action","parameters"],"properties":{
                    "action":{"type":"string","description":"Any indexed action with the Edit workspace content permission, except edit.batch, media.import and motion_background.save."},
                    "parameters":{"type":"object","description":"The parameters of that action without workspaceId and revision."}
                }
            }}),
        )],
        &[],
    );
    for &(domain, _, label) in COLLECTIONS {
        add(
            &format!("{domain}.list"),
            Catalog,
            label,
            &[],
            &[
                ("query", &text),
                ("offset", &integer),
                (
                    "limit",
                    &json!({"type":"integer","minimum":1,"maximum":100,"default":25}),
                ),
            ],
        );
        add(
            &format!("{domain}.get"),
            Catalog,
            "Read one stored definition by ID.",
            &[("id", &id)],
            &[],
        );
    }
    add(
        "workspace.details",
        Catalog,
        "Read prop folder names and the workspace revision.",
        &[],
        &[],
    );
    add(
        "theme.layout",
        Catalog,
        "Read one raw layout by theme ID and layout ID.",
        &[("id", &id), ("layoutId", &id)],
        &[],
    );
    add(
        "live.result",
        Access::LiveResult,
        "Check the outcome of a queued live command using requestId.",
        &[("requestId", &id)],
        &[],
    );
    let object = json!({"type":"object"});
    let bool_value = json!({"type":"boolean"});
    let seconds = json!({"type":"number"});
    let ids = json!({"type":"array","items":id,"minItems":1});
    let placement = json!({"enum":["before","after"]});
    for (name, description) in [
        ("timer.status", "Read timer runs and the server clock in milliseconds."),
        ("stage_message.status", "Read the live stage message and its visibility."),
        ("ticker.status", "Read the active ticker, playback position and generation."),
        ("timeline.status", "Read the accepted timeline target and the expected fields required by timeline.control."),
        ("recording.status", "Read recording and finalization status, counters, and any encoder error."),
    ] {
        add(name, Access::Status, description, &[], &[]);
    }
    let cue_page = [
        ("offset", &integer),
        (
            "limit",
            &json!({"type":"integer","minimum":1,"maximum":100,"default":25}),
        ),
    ];
    add(
        "presentation.cues",
        Catalog,
        "List exact cue occurrences in a library presentation or its arrangement.",
        &[("libraryId", &id), ("presentationId", &id)],
        &[("arrangementId", &id), cue_page[0], cue_page[1]],
    );
    add(
        "playlist.cues",
        Catalog,
        "List exact cue occurrences for one playlist entry, including repeats in its arrangement.",
        &[("playlistId", &id), ("playlistEntryId", &id)],
        &cue_page,
    );
    add("cue.take", Live, "Take one cue from presentation.cues or playlist.cues. Copy the target fields and cue IDs from that read.", &[
        ("presentationId",&id),("slideId",&id)
    ], &[("libraryId",&id),("playlistId",&id),("playlistEntryId",&id),("arrangementId",&id),("cueInstanceId",&id)]);
    for (name, description) in [
        (
            "cue.next",
            "Take the next enabled slide in the active arrangement.",
        ),
        (
            "cue.previous",
            "Take the previous enabled slide in the active arrangement.",
        ),
        ("clear.all", "Run the built-in Clear All action."),
        (
            "recording.stop",
            "Stop the active file recording and finalize it.",
        ),
    ] {
        add(name, Live, description, &[], &[]);
    }
    add(
        "clear.layer",
        Live,
        "Clear one live output layer.",
        &[(
            "layer",
            &json!({
                "type":"string","enum":["slide","media","music","props","messages","announcements","videoInput"]
            }),
        )],
        &[],
    );
    add(
        "clear_group.run",
        Live,
        "Run a saved clear group.",
        &[("id", &id)],
        &[],
    );
    add(
        "stage_message.control",
        Live,
        "Edit, show, hide or clear the operator message on stage displays.",
        &[(
            "mode",
            &json!({"type":"string","enum":["edit","show","hide","clear"]}),
        )],
        &[("text", &text)],
    );
    add(
        "timer.control",
        Live,
        "Start, stop, reset or increment a saved timer.",
        &[
            ("id", &id),
            (
                "mode",
                &json!({"type":"string","enum":["start","stop","reset","increment"]}),
            ),
        ],
        &[(
            "seconds",
            &json!({"type":"number","description":"Signed adjustment required for increment."}),
        )],
    );
    add(
        "timer.edit",
        Edit,
        "Create, update, reorder or delete a timer.",
        &[(
            "mutation",
            &json!({
                "type":"object","required":["type"],"properties":{
                    "type":{"enum":["create","update","reorder","delete"]},"baseName":id,"timerId":id,"targetTimerId":id,"placement":placement,
                    "patch":{"type":"object","properties":{
                        "name":id,"type":{"enum":["countdown","countdown-to-time","elapsed"]},"durationSeconds":seconds,
                        "targetTimeSeconds":{"type":["number","null"]},"elapsedStartSeconds":{"type":["number","null"]},
                        "elapsedEndSeconds":{"type":["number","null"]},"allowsOverrun":bool_value,"format":{"type":["object","null"]}
                    }}
                }
            }),
        )],
        &[],
    );
    add(
        "ticker.control",
        Live,
        "Play a saved ticker or control the exact active generation returned by ticker.status.",
        &[(
            "mode",
            &json!({"type":"string","enum":["play","pause","resume","clear","seek"]}),
        )],
        &[
            ("id", &id),
            ("generation", &integer),
            (
                "seconds",
                &json!({"type":"number","minimum":0,"maximum":86400}),
            ),
        ],
    );
    add(
        "recording.start",
        Live,
        "Start file recording using one saved recording preset.",
        &[("id", &id)],
        &[],
    );
    add("timeline.control", Live, "Play, pause, rewind or seek a library or playlist timeline. Copy expected state fields from timeline.status.", &[
        ("presentationId",&id),
        ("mode",&json!({"type":"string","enum":["play","pause","rewind","seek"]})),
        ("expected",&json!({"type":"object","additionalProperties":false,
            "required":["itemId","playlistId","playlistEntryId","generation"],
            "properties":{
                "itemId":{"type":["string","null"]},"playlistId":{"type":["string","null"]},
                "playlistEntryId":{"type":["string","null"]},"generation":{"type":["string","null"]}
            }
        }))
    ], &[("libraryId",&id),("playlistId",&id),("playlistEntryId",&id),("arrangementId",&id),
        ("seconds",&json!({"type":"number","minimum":0,"maximum":86400,"description":"Required for seek."}))]);
    add("presentation.edit", Edit, "Edit slides, operator notes, title or timeline in a saved presentation. setSlideContents takes the text of many slides at once in changes. Read presentation.get for the existing native document.", &[
        ("id",&id),("operation",&json!({"type":"object","required":["type"],"properties":{
            "type":{"enum":["setTitle","setOperatorNotes","setSlideContents","setSlideNotes","setSlideName","setSlideEnabled","setSlidesTheme","setSlideDocument","setTimeline","insertBlankSlide","deleteSlide","reorderSlide"]},
            "title":text,"operatorNotes":text,"slideId":id,"notes":text,"name":text,"enabled":bool_value,
            "slideIds":ids,"assignment":{"type":["string","null"]},"timeline":object,
            "slides":{"type":"array","items":object},"changes":{"type":"array","items":{
                "type":"object","required":["slideId","content"],"properties":{"slideId":id,"content":text}
            }},
            "afterSlideId":{"type":["string","null"]},"targetIndex":integer
        }}))
    ], &[]);
    add(
        "presentation.arrangement",
        Edit,
        "Create, rename, select, duplicate, delete or reorder an arrangement or its sections.",
        &[
            ("id", &id),
            (
                "operation",
                &json!({"type":"object","required":["type"],"properties":{
                    "type":{"enum":["createArrangement","renameArrangement","duplicateArrangement","setSelectedArrangement","deleteArrangement","moveArrangement","addArrangementSection","insertArrangementSection","removeArrangementSection","moveArrangementSection"]},
                    "arrangementId":id,"name":id,"sectionId":id,"sectionIds":ids,"index":integer,"fromIndex":integer,"toIndex":integer
                }}),
            ),
        ],
        &[],
    );
    add(
        "playlist.edit",
        Edit,
        "Edit an existing playlist or its entries. Get exact entry IDs from playlist.get.",
        &[(
            "mutation",
            &json!({
                "type":"object","required":["type","playlistId"],"properties":{
                    "type":{"enum":["rename","addEntry","createEntry","renameEntry","setHeader","setEntriesHidden","setEntryArrangement","setPlaceholderLink","deleteEntry","reorderEntries"]},
                    "playlistId":id,"itemIds":ids,"skipExisting":bool_value,"entryType":{"enum":["header","placeholder"]},
                    "entryId":id,"entryIds":ids,"targetEntryId":id,"placement":placement,"title":id,"color":text,
                    "arrangementId":text,"linkedItemId":text,"hidden":bool_value
                }
            }),
        )],
        &[],
    );
    let settings_revision =
        json!({"type":"integer","minimum":0,"description":"From audio_output.get or screen.list."});
    for (name, description) in [
        ("screen.list", "Read effective audience and stage output configurations with workspace and settings revisions."),
        ("screen.displays", "Read connected monitor IDs and display dimensions for output targeting."),
        ("audio_output.get", "Read audio output and inspector monitoring settings with the settings revision."),
        ("audio_output.devices", "List system audio output devices."),
        ("audio_input.devices", "List system audio capture devices and their channel counts."),
        ("video_input.cameras", "List capture camera device names."),
        ("video_input.ndi_sources", "Discover NDI sources available through the configured NDI runtime."),
    ] {
        add(name, Catalog, description, &[], &[]);
    }
    add(
        "audio_input.status",
        Access::Status,
        "Read audio input capture status and available metering.",
        &[],
        &[],
    );
    for (domain, description, properties) in [
        ("look", "Create or edit an Audience Look. Set screenLooks using screen IDs from screen.list. An empty mask or theme ID clears that override.", json!({
            "title":id,"transitionSeconds":{"type":"number","minimum":0,"maximum":10},
            "screenLooks":{"type":"array","items":{"type":"object","required":["screenId"],"properties":{
                "screenId":id,"lookLayers":{"type":"object","additionalProperties":{"type":"boolean"}},
                "maskId":{"type":["string","null"]},"presentationThemeId":{"type":["string","null"]}
            }}}
        })),
        ("audio_input", "Create or edit an audio input. A configured capture uses a deviceName or ndiSource and channels or routing. To disconnect it, set capture to null and behaviorMode to off.", json!({
            "title":id,"behaviorMode":{"enum":["off","on","auto-on","auto-off"]},
            "linkedVideoInputIds":{"type":"array","items":id},
            "capture":{"type":["object","null"],"required":["levelDb","delayMs","latencyMs"],"properties":{
                "deviceName":id,"ndiSource":{"type":"object","required":["name","urlAddress"]},
                "channels":{"type":"array","items":{"type":"integer"},"minItems":2,"maxItems":2},
                "routing":{"type":"object","description":"Native sourceChannels, busChannels, and routes with input, bus, levelDb and muted."},
                "levelDb":{"type":"number"},"delayMs":integer,"latencyMs":integer
            }}
        })),
        ("video_input", "Create or edit a camera or NDI input. Switching sources replaces the old source. Set a source to null to disconnect it.", json!({
            "title":id,"scale":{"enum":["fit","fill","stretch"]},
            "ndiSource":{"type":["object","null"],"required":["name","urlAddress"],"properties":{"name":id,"urlAddress":id}},
            "cameraSource":{"type":["object","null"],"required":["deviceName","width","height","fps"],"properties":{"deviceName":id,"width":integer,"height":integer,"fps":{"type":"number"}}}
        })),
    ] {
        add(&format!("{domain}.save"), Edit, description, &[("patch", &json!({
            "type":"object","additionalProperties":false,"properties":properties
        }))], &[("id", &id)]);
        add(&format!("{domain}.delete"), Edit, "Delete a stored preset by ID.", &[("id", &id)], &[]);
    }
    add("screen.edit", Access::Configure, "Configure an audience or stage output. Read screen.list for current settings and screen.displays for monitor IDs.", &[
        ("settingsRevision",&settings_revision), ("revision",&integer), ("mutation",&json!({
            "type":"object","required":["type"],"properties":{
                "type":{"enum":["add","update","delete","setLookLayer","setGroupEnabled","setStageAssignment","clearStageAssignment"]},
                "screenType":{"enum":["audience","stage"],"description":"For add or setGroupEnabled."},
                "baseLabel":{"type":"string","description":"Required for add."},
                "outputTarget":{"type":"object","description":"Optional native output device target for add."},
                "screenId":id,"layoutId":{"type":"string","description":"Required for setStageAssignment. Read stage_layout.list."},
                "layerId":{"enum":["slide","media","music","props","messages","announcements","videoInput"],"description":"Required for setLookLayer."},
                "enabled":{"type":"boolean","description":"Required for setLookLayer or setGroupEnabled."},
                "patch":{"type":"object","description":"Required for update. Supports enabled, disabled (keeps the output off, also when its group is switched on), label, targetType, targetId, outputLayout, ndiName, ndiResolution, ndiWidth, ndiHeight, ndiFramerate, ndiAlphaMode, outputFormat, contentDestination, videoDelay, projectorCorrection, keyFill and testPattern."}
            }
        }))
    ], &[]);
    add("audio_output.save", Access::Configure, "Edit a single audio output section. Set device, deviceLabel, level, delay, enabled or native routing. Inspector monitoring supports device, level and routing.", &[
        ("settingsRevision",&settings_revision),
        ("section",&json!({"type":"string","enum":["main","sdiNdi","inspector"]})),
        ("patch",&json!({"type":"object","properties":{
            "device":id,"deviceLabel":text,"enabled":{"type":"boolean"},
            "level":{"type":"number","minimum":-60,"maximum":6},"delay":integer,"routing":object
        }})),
    ], &[]);
    add(
        "look.activate",
        Live,
        "Apply an Audience Look to the live outputs.",
        &[("id", &id)],
        &[],
    );
    add(
        "video_input.show",
        Live,
        "Show a configured camera or NDI video input.",
        &[("id", &id)],
        &[],
    );
    add(
        "video_input.clear",
        Live,
        "Clear the current live video input.",
        &[],
        &[],
    );
    add(
        "audio_input.control",
        Live,
        "Override the live audio input mode or gain without saving the preset.",
        &[("id", &id)],
        &[
            (
                "mode",
                &json!({"type":"string","enum":["off","on","auto-on","auto-off"]}),
            ),
            (
                "levelDb",
                &json!({"type":"number","minimum":-60,"maximum":6}),
            ),
        ],
    );
    add(
        "media_library.tracks",
        Catalog,
        "Read ordered audio tracks for playlist navigation.",
        &[("id", &id)],
        &[],
    );
    let layout = json!({
        "type":"object","required":["name","width","height","layers"],
        "properties":{
            "id":id,"name":id,"width":{"type":"number","minimum":1,"maximum":16384},
            "height":{"type":"number","minimum":1,"maximum":16384},
            "layers":{"type":"array","items":{"type":"object"},"description":"Native Presenter Orbit canvas layers. Read an existing layout for an example."}
        }
    });
    for (domain, description, patch) in [
        ("macro", "Create or edit a macro. Omit id to create, and omit fields to preserve them on edit.", json!({
            "title":id,"collectionIds":{"type":"array","items":id},
            "actions":{"type":"array","items":{"type":"object","required":["id","type"],"properties":{
                "id":id,"type":{"enum":["clear","prop","message","media"]},
                "targetId":{"type":"string","description":"An existing prop, message or media ID."},
                "targetLayer":{"enum":["all","slide","background","prop","audio","messages","video-input","announcements"],"description":"Required for clear."},
                "value":{"enum":["show","clear"],"description":"Required for prop and message."}
            }}}
        })),
        ("message", "Create or edit a message. Supply title and themeId when creating. Omitted fields are preserved on edit.", json!({
            "title":id,"text":text,"themeId":id,"themeSlideId":{"type":["string","null"],"description":"Raw layout ID. Null selects the first layout."},
            "clearType":{"enum":["manual","after-time","after-timers"]},"clearAfterSeconds":{"type":"number","exclusiveMinimum":0},
            "tokens":{"type":"array","items":{"type":"object","required":["id","name","type"],"properties":{
                "id":id,"name":id,"type":{"enum":["text","timer"]},"timerId":id
            }}},"tokenValues":{"type":"object","additionalProperties":{"type":"string"}}
        })),
        ("theme", "Create or edit a theme. Supply title and native slides for a new theme. Use theme.layout.save for a single layout.", json!({
            "title":id,"slides":{"type":"array","items":layout}
        })),
    ] {
        add(&format!("{domain}.save"), Edit, description, &[("patch", &json!({
            "type":"object","minProperties":1,"additionalProperties":domain == "theme","properties":patch
        }))], &[("id", &id)]);
        add(&format!("{domain}.delete"), Edit, "Delete one stored definition by ID.", &[("id", &id)], &[]);
    }
    add("theme.layout.save", Edit, "Add or replace one native layout, including layers and styles. Omit layoutId to add a layout with a generated ID.", &[("id", &id), ("layout", &layout)], &[("layoutId", &id)]);
    add(
        "theme.layout.delete",
        Edit,
        "Delete one layout by its raw ID in the theme.",
        &[("id", &id), ("layoutId", &id)],
        &[],
    );
    add(
        "prop.edit",
        Edit,
        "Apply a prop or prop folder edit. Discover the supported mutation types in this schema.",
        &[(
            "mutation",
            &json!({
                "type":"object",
                "description":"create with baseTitle and optional folder, rename with propId and title, updateDocument with propId and native slide, delete with propId, move or duplicate with propId and folder, paste with prop and optional folder, setAutoClear with propId and seconds, setTransition with propId and transition. Folder edits use createFolder, renameFolder, duplicateFolder, deleteFolder or reorderFolders.",
                "required":["type"],"properties":{"type":{"enum":["create","rename","updateDocument","delete","move","duplicate","paste","setAutoClear","setTransition","reorder","createFolder","renameFolder","duplicateFolder","deleteFolder","reorderFolders"]}}
            }),
        )],
        &[],
    );
    add("media_library.edit", Edit, "Manage graphics or audio playlists and folders. Create with baseTitle, libraryType (playlist or folder) and mediaType (audio or graphics). Rename with libraryId and title. Add an existing asset with libraryId and mediaId.", &[("mutation", &json!({
        "type":"object","required":["type"],"properties":{"type":{"enum":["create","rename","duplicate","delete","deleteMany","reorder","moveParent","setCollapsed","addAsset"]}}
    }))], &[]);
    add("motion_background.catalog", Catalog, "List moving background presets, looks, overlays, finishes, palettes and example studio components.", &[], &[]);
    add(
        "motion_background.preset",
        Catalog,
        "Inspect a starter design by preset key from motion_background.catalog.",
        &[("preset", &id)],
        &[],
    );
    add("motion_background.save", Edit, "Create from preset or copy from sourceId. Supply id to update in place. Apply optional nested design changes to the chosen base. Use motion_background.get to inspect motionBackground. Saving never triggers playback. Returns the media id.", &[
        ("title", &id),
        ("mode", &json!({"type":"string","enum":["live","video","still"],"description":"Live is editable real-time playback. Video renders the loop. Still requires stillPhase."}))
    ], &[
        ("id", &id), ("sourceId", &id), ("preset", &id),
        ("stillPhase", &json!({"type":"number","minimum":0,"maximum":1})),
        ("design", &json!({"type":"object","description":"Merge fields recursively. Arrays replace whole lists. Use darkColor, lightColor, midColors (3 hex colors), speed (0.5–2), intensity (0–2), style (look, loopSeconds 4–30, fps 24/30/60, resolution, effects), studio (layers, filters, timer, audioSource, caption, folder, favorite). Set timer to null to remove it."}))
    ]);
    add("media.import", Edit, "Import a local image, video or audio file into an existing playlist of the matching media type.", &[("path", &id), ("libraryId", &id)], &[]);
    add(
        "media.rename",
        Edit,
        "Rename a media asset in its playlist.",
        &[("id", &id), ("title", &id)],
        &[],
    );
    add(
        "media.delete",
        Edit,
        "Remove an asset from its media playlist by ID.",
        &[("id", &id)],
        &[],
    );
    add(
        "macro.run",
        Live,
        "Run a macro by ID. Returns a requestId for live.result.",
        &[("id", &id)],
        &[],
    );
    add(
        "message.show",
        Live,
        "Show a message by ID. Returns a requestId for live.result.",
        &[("id", &id)],
        &[],
    );
    add(
        "message.clear",
        Live,
        "Clear the current message. Returns a requestId for live.result.",
        &[],
        &[],
    );
    for (name, description) in [
        ("prop.show", "Show a prop by ID."),
        ("prop.clear", "Clear a prop by ID."),
        (
            "media.trigger",
            "Trigger an existing audio, video or image asset by ID.",
        ),
    ] {
        add(name, Live, description, &[("id", &id)], &[]);
    }
    add("media.transport", Live, "Control the current media or music selection. Get id and selectionId from get_live_status.", &[
        ("id", &id), ("selectionId", &integer),
        ("mode", &json!({"type":"string","enum":["play","pause","stop","restart","inPoint","outPoint","seek","previous","next"]})),
    ], &[
        ("position", &json!({"type":"number","minimum":0,"maximum":1,"description":"Required for seek."})),
        ("playlistId", &json!({"type":"string","description":"Required for previous and next."})),
        ("playlistOrder", &json!({"type":"array","items":id,"description":"Exact list of track IDs from media_library.tracks, required for previous and next."})),
    ]);
    actions
}
