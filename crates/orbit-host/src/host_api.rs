//! The host's call surface: the bridge dispatcher and the raw frame renderers.
//!
//! Every call blocks, so a shell runs them off its UI thread.

use super::*;

fn finish_operator_cue(
    state: &AppState,
    command: &str,
    response: &mut Value,
) -> Result<(), String> {
    if matches!(command, "nextSlide" | "previousSlide") && response["status"] == "not-ready" {
        let output = lock_output_snapshot_state(&state.output_snapshot)?;
        response["presentationNextAnchor"] = output
            .cache
            .as_ref()
            .map(|cache| cache.snapshot["presentationNextAnchor"].clone())
            .unwrap_or(Value::Null);
        return Ok(());
    }
    if response["ok"] != true {
        return Err(response["error"]
            .as_str()
            .unwrap_or("The cue command was not accepted.")
            .to_string());
    }
    Ok(())
}

impl Host {
    /// Activate a workspace and return its metadata and shared records to the desktop controller.
    pub fn load_workspace_records(
        &self,
        path: &str,
    ) -> Result<(Value, workspace_document::WorkspaceDocument), String> {
        load_workspace(self, self.state::<AppState>(), json!(path))
            .inspect_err(|error| record_bridge_error(self, "loadWorkspace", error))
    }

    pub fn workspace_package_with_progress(
        &self,
        args: &[Value],
        mut progress: impl FnMut(PackageProgress),
    ) -> Result<Value, String> {
        workspace_sync_commands::package(self, self.state::<AppState>(), args, &mut progress)
    }

    pub fn import_presentation_files_with_progress(
        &self,
        args: &[Value],
        progress: impl Fn(usize, usize, usize) -> bool + Send + Sync + 'static,
    ) -> Result<Value, String> {
        portable_bundle_commands::import_files(self, self.state::<AppState>(), args, progress)
    }

    pub fn save_motion_background_with_progress(
        &self,
        args: &[Value],
        progress: impl Fn(u8) -> bool,
    ) -> Result<Value, String> {
        save_motion_background(self.state::<AppState>(), args, progress)
    }

    pub fn select_media_files(&self) -> Option<Vec<std::path::PathBuf>> {
        FileDialog::new()
            .set_title("Import media")
            .add_filter(
                "Images and videos",
                &[
                    "png", "jpg", "jpeg", "webp", "gif", "bmp", "tif", "tiff", "svg", "mp4", "mov",
                    "mkv", "webm", "avi",
                ],
            )
            .pick_files()
    }

    pub fn select_video_input_thumbnail(&self) -> Result<Option<Vec<u8>>, String> {
        use std::io::Read as _;

        let Some(path) = FileDialog::new()
            .set_title("Choose thumbnail")
            .add_filter(
                "Images",
                &["png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff"],
            )
            .pick_file()
        else {
            return Ok(None);
        };
        let mut bytes = Vec::new();
        const MAX_BYTES: u64 = 16 * 1024 * 1024;
        std::fs::File::open(path)
            .and_then(|file| file.take(MAX_BYTES + 1).read_to_end(&mut bytes))
            .map_err(|error| error.to_string())?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err("The thumbnail image exceeds 16 MiB.".into());
        }
        let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
            .with_guessed_format()
            .map_err(|error| error.to_string())?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(8192);
        limits.max_image_height = Some(8192);
        limits.max_alloc = Some(128 * 1024 * 1024);
        reader.limits(limits);
        let image = reader.decode().map_err(|error| error.to_string())?;
        let mut png = std::io::Cursor::new(Vec::new());
        image
            .thumbnail(320, 180)
            .write_to(&mut png, image::ImageFormat::Png)
            .map_err(|error| error.to_string())?;
        Ok(Some(png.into_inner()))
    }

    /// A bounded bin thumbnail from the UI's current media snapshot, without rereading workspace files.
    pub fn render_media_thumbnail(
        &self,
        workspace: &str,
        item: &Value,
    ) -> Result<native_compositor::NativeFrame, String> {
        let path = active_workspace(
            self.state::<AppState>(),
            Value::String(workspace.to_string()),
        )?;
        media_thumbnail::thumbnail_image(&path, item)
    }

    pub fn render_background_preview(
        &self,
        css: &str,
    ) -> Result<native_compositor::NativeFrame, String> {
        native_compositor::render_scene_still(&json!({"backgroundCss":css}), 160, 90)
    }

    /// UI-only asset preview, as large as the picture itself within the preview size. This never creates a program sink or writes workspace data.
    pub fn render_media_asset_preview(
        &self,
        workspace: &str,
        mut item: Value,
        seconds: f64,
        stream: &mut Option<native_compositor::NativeCompositor>,
        clock_revision: Option<u64>,
    ) -> Result<native_compositor::NativeFrame, String> {
        if !seconds.is_finite() || seconds < 0. {
            return Err("Preview position must be finite and non-negative.".into());
        }
        let path = active_workspace(self.state::<AppState>(), json!(workspace))?;
        let source = media_thumbnail::asset_path(&path, &item)?;
        item["sourcePath"] = json!(&source);
        let video = item["type"] == "video";
        if let Some(mode) = motion_background::media_decoding_mode(&item) {
            item["mediaHardwareDecoding"] = json!(mode);
        }
        if item["type"] != "image" && !video {
            return Err("Visual preview requires an image or video.".into());
        }
        item["type"] = json!(if video { "Video" } else { "Image" });
        item["mediaType"] = json!(if video { "video" } else { "image" });
        let (width, height) = INSPECTOR_PREVIEW_SIZE;
        item["bounds"] = json!({"x":0,"y":0,"width":width,"height":height});
        item["mediaPlaybackState"] = json!({
            "status": if clock_revision.is_some() { "playing" } else { "paused" },
            "currentTime": seconds,
            "clockRevision": clock_revision.unwrap_or_else(|| seconds.to_bits())
        });
        let scene = json!({"backgroundCss":"transparent","presentationThemeSlide":{"width":width,"height":height,"layers":[&item]}});
        if clock_revision.is_none() {
            *stream = None;
        }
        let compositor =
            stream.get_or_insert_with(native_compositor::NativeCompositor::new_static_preview);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let frame = compositor.try_render_preview_for("media-asset", &scene, width, height)?;
            if !frame.dynamic_media {
                return frame.trim_to_picture(&item, || {
                    let image = native_render::NativeRenderRuntime::new_static_preview()
                        .image_frame(&source)?
                        .image;
                    Ok((image.width(), image.height()))
                });
            }
            if std::time::Instant::now() >= deadline {
                return Err("Media preview did not produce a decoded frame.".into());
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    /// Persist the inspector's already rendered frame through the ordinary thumbnail transaction.
    pub fn save_inspector_thumbnail(
        &self,
        args: &[Value],
        asset: &Value,
        frame: &native_compositor::NativeFrame,
    ) -> Result<Value, String> {
        update_video_thumbnail(
            self.state::<AppState>(),
            "setVideoThumbnail",
            args,
            Some((asset, frame)),
        )
    }

    /// Serialize native operator edits against cues, automation, and workspace switches.
    pub fn edit_operator_output(
        &self,
        workspace: &str,
        edit: impl FnOnce(&mut Value) -> Result<(), String>,
    ) -> Result<Value, String> {
        self.edit_operator_output_inner(workspace, false, edit)
    }

    /// Puts saved screens in the output. A switched screen is already there, so the scene is not copied for it.
    pub fn set_operator_screens(
        &self,
        workspace: &str,
        screen_config: Value,
    ) -> Result<Value, String> {
        let state = self.state::<AppState>();
        {
            let guard = lock_workspace_io(state)?;
            guard.require_active(std::path::Path::new(workspace))?;
            let output = lock_output_snapshot_state(&state.output_snapshot)?;
            if let Some(cached) = output.cache.as_ref().filter(|cached| {
                !cached.dirty && cached.snapshot.get("screenConfig") == Some(&screen_config)
            }) {
                return Ok(
                    json!({"ok":true,"changed":false,"revision":cached.revision,"patch":{}}),
                );
            }
        }
        self.edit_operator_output(workspace, |snapshot| {
            snapshot["screenConfig"] = screen_config;
            Ok(())
        })
    }

    pub fn edit_operator_output_before_save(
        &self,
        workspace: &str,
        edit: impl FnOnce(&mut Value) -> Result<(), String>,
    ) -> Result<Value, String> {
        self.edit_operator_output_inner(workspace, true, edit)
    }

    fn edit_operator_output_inner(
        &self,
        workspace: &str,
        before_save: bool,
        edit: impl FnOnce(&mut Value) -> Result<(), String>,
    ) -> Result<Value, String> {
        let state = self.state::<AppState>();
        let workspace_io = if before_save {
            active_workspace(state, json!(workspace))?;
            None
        } else {
            let guard = lock_workspace_io(state)?;
            guard.require_active(std::path::Path::new(workspace))?;
            Some(guard)
        };
        let rss = state
            .rss_output
            .lock()
            .map_err(|_| "Output RSS state is unavailable.")?
            .snapshot();
        let mut output = lock_output_snapshot_state(&state.output_snapshot)?;
        let previous = &output
            .cache
            .as_ref()
            .ok_or("Native output is not ready.")?
            .snapshot;
        if before_save && previous["playbackWorkspacePath"].as_str() != Some(workspace) {
            return Err("The output is switching workspaces.".into());
        }
        let mut next = previous.clone();
        edit(&mut next)?;
        let patch = next
            .as_object()
            .ok_or("Output snapshot must be an object.")?
            .iter()
            .filter(|(key, value)| previous.get(*key) != Some(*value))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect::<serde_json::Map<_, _>>();
        let changed = next != *previous;
        let (revision, pending) =
            commit_native_output_snapshot(state, &mut output, next, &rss, None, None)?;
        drop(output);
        drop(workspace_io);
        schedule_output_rss_refreshes(self, pending);
        let response = json!({"ok":true,"changed":changed,"revision":revision,"patch":patch});
        if changed {
            self.emit_to("main", "native-output-state-patch", response.clone())?;
        }
        Ok(response)
    }

    /// Take a slide of a presentation that is not stored in the workspace. The scene keeps the whole `item`, so
    /// next and previous walk its slides.
    pub fn show_unsaved_slide(
        &self,
        workspace: &str,
        item: &Value,
        slide_id: &str,
    ) -> Result<Value, String> {
        self.edit_operator_output_before_save(workspace, |live| {
            let mut selected = live.clone();
            selected["liveItem"] = item.clone();
            for key in ["livePlaylistId", "livePlaylistEntryId", "liveCueInstanceId"] {
                selected[key] = Value::Null;
            }
            let (next, _) =
                select_remote_slide_in_output_snapshot(&selected, &json!({"id": slide_id}))?
                    .ok_or("The slide could not be selected.")?;
            *live = next;
            Ok(())
        })
    }

    /// Repeats the slide on air on the linked computers after an operator cue.
    pub fn share_live_slide(&self) -> Result<(), String> {
        crate::network_link_commands::share_live_slide(self)
    }

    /// Runs the action of a cue, on the timeline on air, on the linked computers.
    pub fn share_timeline_action(&self, cue_id: &str) -> Result<(), String> {
        crate::network_link_commands::share_timeline_action(self, cue_id)
    }

    /// Repeats an operator's action, such as a macro or media, on the linked computers.
    pub fn share_action(&self, workspace: &str, action: &Value) -> Result<(), String> {
        crate::network_link_commands::share_action(self, workspace, action)
    }

    /// Operator cue commands share the native coordinator used by Remote, without network dispatch.
    pub fn execute_cue_command(&self, command: &str, payload: &Value) -> Result<Value, String> {
        if !matches!(
            command,
            "cue" | "libraryCue" | "playlistCue" | "nextSlide" | "previousSlide"
        ) {
            return Err("Unsupported operator cue command.".into());
        }
        let state = self.state::<AppState>();
        let _workspace_guard = if matches!(command, "nextSlide" | "previousSlide") {
            Some(lock_workspace_io(state)?)
        } else {
            None
        };
        let path = state
            .active_workspace
            .lock()
            .map_err(|_| "Workspace state is unavailable.")?
            .clone()
            .ok_or("An active workspace is required.")?;
        if payload["workspacePath"].as_str() != path.to_str() {
            return Err("The operator cue command belongs to a different workspace.".into());
        }
        let mut response = match command {
            "playlistCue" => remote_controls::execute(self, state, "operatorPlaylistCue", payload)?,
            "libraryCue" => remote_controls::execute(self, state, "operatorLibraryCue", payload)?,
            _ => execute_native_remote_command(self, command, payload)?,
        };
        finish_operator_cue(state, command, &mut response)?;
        Ok(response)
    }

    /// Controls a published timer without waiting for workspace edits.
    pub fn execute_operator_timer(
        &self,
        workspace: &str,
        id: &str,
        action: &str,
    ) -> Result<Value, String> {
        let response = remote_controls::execute_operator_timer(
            self,
            self.state::<AppState>(),
            workspace,
            id,
            action,
        )?;
        if response["ok"] != true {
            return Err(response["error"]
                .as_str()
                .unwrap_or("The timer command was not accepted.")
                .to_owned());
        }
        Ok(response)
    }

    /// Take or navigate the visible operator slides while workspace edits are queued.
    pub fn execute_operator_cue_before_save(
        &self,
        command: &str,
        payload: &Value,
        workspace_revision: u64,
        presentation_preview: Option<&Value>,
        slide_transition: Option<&Value>,
    ) -> Result<Value, String> {
        if let Some(transition) = slide_transition.filter(|transition| !transition.is_null()) {
            native_transitions::validate(transition)?;
        }
        let state = self.state::<AppState>();
        let mut response = if matches!(command, "nextSlide" | "previousSlide") {
            let path = active_workspace(state, payload["workspacePath"].clone())?;
            execute_native_remote_slide_navigation(
                self,
                state,
                if command == "nextSlide" { 1 } else { -1 },
                path.to_str(),
                presentation_preview,
                slide_transition,
            )?
        } else {
            remote_controls::execute_operator_cue_before_save(
                self,
                state,
                command,
                payload,
                workspace_revision,
                presentation_preview,
                slide_transition,
            )?
        };
        finish_operator_cue(state, command, &mut response)?;
        Ok(response)
    }

    /// The same occurrence identities and master/arrangement order as native program output.
    pub fn presentation_cues(
        item: &Value,
        arrangement: &str,
        occurrence: Option<&str>,
    ) -> Result<Vec<Value>, String> {
        let mut item = item.clone();
        if !item["slides"].is_array() {
            return Err("Presentation slides must be an array.".into());
        }
        item["selectedArrangementId"] = json!(arrangement);
        output_arrangement::resolve_live_arrangement_slides(&item, None, occurrence)
            .ok_or_else(|| "The cue arrangement is unavailable.".to_string())
    }
    /// Refresh monitor topology; only output hosts reapply physical routing.
    pub fn refresh_output_displays(&self) -> Result<(), String> {
        let state = self.state::<AppState>();
        if state.output_role == OutputRole::Controller {
            return self.emit("output:displays-changed", serde_json::json!({}));
        }
        let snapshot = lock_output_snapshot_state(&state.output_snapshot)?;
        let unavailable = match snapshot.cache.as_ref() {
            Some(cached) => cached
                .snapshot
                .get("screenConfig")
                .ok_or_else(|| "The output snapshot has no screen configuration.".to_string())
                .and_then(output_layout::expand)
                .and_then(|config| synchronize_display_outputs_locked(self, state, &config)),
            None => Ok(None),
        };
        drop(snapshot);
        // The display list changed even when an output could not follow it; the caller reports the error after it.
        self.emit("output:displays-changed", serde_json::json!({}))?;
        unavailable?.map_or(Ok(()), Err)
    }
    /// A frozen cue preview, composed by the same theme/scene builder as program output.
    pub fn render_cue_still(
        &self,
        snapshot: &Value,
        item: &Value,
        slide: &Value,
        playlist_id: &str,
        width: u32,
        height: u32,
    ) -> Result<native_compositor::NativeFrame, String> {
        self.render_cue_still_with_background(
            snapshot,
            item,
            slide,
            playlist_id,
            (width, height),
            None,
        )
    }

    pub const CUE_PREVIEW_SCENE_FIELDS: [&'static str; 13] = [
        "themes",
        "libraries",
        "playlist",
        "media",
        "videoInputs",
        "backgrounds",
        "groupSettings",
        "countdownTimers",
        "countdownTimerRuns",
        "ccliTemplate",
        "ccliDisplayEnabled",
        "ccliDisplayLocation",
        "ccliLicenseNumber",
    ];

    pub fn render_cue_still_with_background(
        &self,
        snapshot: &Value,
        item: &Value,
        slide: &Value,
        playlist_id: &str,
        (width, height): (u32, u32),
        background: Option<&str>,
    ) -> Result<native_compositor::NativeFrame, String> {
        let mut scene = Self::cue_preview_scene(snapshot, &Value::Null, item, slide, playlist_id)?;
        if let Some(input) = native_compositor::preview_video_input_at(
            snapshot,
            slide,
            snapshot["liveVideoInputId"].as_str(),
            width,
            height,
        ) {
            scene["videoInputSlide"] = input;
        }
        if let Some(background) = background {
            scene["backgroundCss"] = json!(background);
        }
        native_compositor::render_scene_still(&scene, width as usize, height as usize)
    }

    /// `general` supplies the general settings that a workspace document, unlike an output snapshot, does not hold.
    pub(crate) fn cue_preview_scene(
        snapshot: &impl WorkspaceRead,
        general: &Value,
        item: &Value,
        slide: &Value,
        playlist_id: &str,
    ) -> Result<Value, String> {
        let mut input = json!({
            "liveItem": item, "liveItemId": item["id"], "liveSlide": slide, "liveSlideId": slide["id"],
            "livePlaylistId": if playlist_id.is_empty() { Value::Null } else { json!(playlist_id) },
            "liveBuildStep": 0, "backgroundId": slide["mediaBackgroundId"],
            "backgroundScale": "fit", "backgroundPlayback": "stop", "backgroundEndBehavior": "hold",
            "screenConfig": { "cue-preview": { "lookLayers": {
                "slide": true, "media": true, "music": false, "props": false,
                "messages": false, "announcements": false, "videoInput": false
            }}},
        });
        for key in Self::CUE_PREVIEW_SCENE_FIELDS {
            if let Some(value) = snapshot.get(key).or_else(|| general.get(key)) {
                input[key] = value.clone();
            }
        }
        let mut scene = output_scene::build_output_scene_state(&input)?
            .remove("cue-preview")
            .ok_or("The cue preview scene was not built.")?;
        if input["backgroundId"].is_null() {
            if let Some(Value::Object(fields)) = native_compositor::preview_asset(snapshot, slide) {
                scene
                    .as_object_mut()
                    .ok_or("Cue preview must be an object.")?
                    .extend(fields);
            }
        }
        if let Some(composed) = scene
            .get_mut("presentationThemeSlide")
            .filter(|slide| slide.is_object())
        {
            composed["ignoreBuilds"] = json!(true);
        }
        Ok(scene)
    }

    /// Runs one bridge method; each method validates its own `args`.
    pub fn invoke(&self, method: &str, args: Vec<Value>) -> Result<Value, String> {
        let state = self.state::<AppState>();
        let result = if method == "listProPresenterWorkspaces" {
            list_pro_presenter_workspaces(&args)
        } else if method == "scanProPresenterWorkspace" {
            scan_pro_presenter_workspace(&args)
        } else if method == "selectProPresenterWorkspace" {
            select_pro_presenter_workspace(self, state, &argument(&args, 0)?, &argument(&args, 1)?)
        } else if method == "checkAppUpdate" {
            self.updater().check(self, false)
        } else if method == "installAppUpdate" {
            self.updater().install(self)
        } else if method == "setVideoThumbnail" || method == "resetVideoThumbnail" {
            update_video_thumbnail(state, method, &args, None)
        } else if method == "renderMediaEffectPreview" {
            let path = active_workspace(state, argument(&args, 0)?.clone())?;
            let media_id = argument(&args, 1)?
                .as_str()
                .ok_or("Media asset id is required.")?
                .to_owned();
            let chain = argument(&args, 2)?.clone();
            media_thumbnail::effect_preview(&path, &media_id, &chain).map(Value::String)
        } else if method == "renderSlideStill" {
            let slide = argument(&args, 0)?.clone();
            let size = |index: usize| {
                argument(&args, index)?
                    .as_u64()
                    .map(|value| value as usize)
                    .ok_or_else(|| "Slide still size must be a whole number.".to_string())
            };
            let (width, height) = (size(1)?, size(2)?);
            native_compositor::render_slide_still(&slide, width, height)
                .and_then(|frame| frame.encode_png())
                .map(|png| {
                    Value::String(format!("data:image/png;base64,{}", workspace::base64(&png)))
                })
        } else if method == "renderTransitionPreview" {
            let effect = argument(&args, 0)?
                .as_str()
                .ok_or("Transition effect id is required.")?
                .to_owned();
            let progress = argument(&args, 1)?
                .as_f64()
                .ok_or("Preview progress must be a number.")?;
            let size = |index: usize| {
                argument(&args, index)?
                    .as_u64()
                    .map(|value| value as usize)
                    .ok_or_else(|| "Preview size must be a whole number.".to_string())
            };
            native_transitions::render_preview(&effect, progress, size(2)?, size(3)?)
                .and_then(|frame| frame.encode_png())
                .map(|png| {
                    Value::String(format!("data:image/png;base64,{}", workspace::base64(&png)))
                })
        } else if method == "probeMediaMetadata" {
            let source = argument(&args, 0)?;
            media_metadata::probe(&source)
        } else if matches!(method, "getTimelineWaveform" | "getMediaWaveformWindow") {
            let path = active_workspace(state, argument(&args, 0)?.clone())?;
            let media_id = argument(&args, 1)?
                .as_str()
                .ok_or("Media asset id is required.")?
                .to_owned();
            if method == "getMediaWaveformWindow" {
                let start = argument(&args, 2)?
                    .as_f64()
                    .ok_or("Waveform start must be a number.")?;
                return native_soundtrack::waveform_window_for_media(&path, &media_id, start);
            }
            let buckets = argument(&args, 2)?
                .as_u64()
                .ok_or("Waveform buckets must be a whole number.")?
                as usize;
            native_soundtrack::waveform_for_media(&path, &media_id, buckets)
        } else if timecode_input::handles(method) {
            timecode_input::invoke_app(self, method, &args)
        } else if method == "getMidiInputStatus" {
            self.state::<midi_input::MidiInputService>()
                .status()
                .and_then(|status| serde_json::to_value(status).map_err(|error| error.to_string()))
        } else if method == "setMidiInputEnabled" {
            let enabled = argument(&args, 0)?
                .as_bool()
                .ok_or("MIDI input enabled state must be a boolean.")?;
            let event_host = self.clone();
            let sink: midi_input::MidiInputSink = Arc::new(move |event| {
                let _ = match event {
                    midi_input::MidiInputEvent::Note(note) => event_host.emit("midi-note", note),
                    midi_input::MidiInputEvent::Ignored(control) => event_host.emit(
                        "trigger-input-ignored",
                        json!({ "source": "midi", "input": control, "reason": "notNote" }),
                    ),
                    midi_input::MidiInputEvent::Status(status) => {
                        let level = if status.error.is_some() {
                            diagnostics::LogLevel::Error
                        } else {
                            diagnostics::LogLevel::Info
                        };
                        let message = format!(
                            "MIDI input enabled: {}, devices: {}. {}",
                            status.enabled,
                            status.devices.len(),
                            status.error.as_deref().unwrap_or("")
                        );
                        record_diagnostic(
                            &event_host,
                            "midi-input",
                            level,
                            "remote",
                            Some(&message),
                        );
                        event_host.emit("midi-input-status", status)
                    }
                };
            });
            self.state::<midi_input::MidiInputService>()
                .set_enabled(&sink, enabled)
                .and_then(|status| serde_json::to_value(status).map_err(|error| error.to_string()))
        } else if network_link_membership::handles(method) {
            network_link_membership::run(self, method, &args)
        } else if network_link_commands::handles(method) {
            network_link_commands::run(self, state, method, &args)
        } else if bible_commands::handles(method) {
            bible_commands::run(self, state, method, &args)
        } else if external_presentation::handles(method) {
            external_presentation::invoke(
                self.state::<external_presentation::ExternalPresentationService>(),
                method,
                &args,
            )
        } else if method == "listNdiSources" {
            self.list_ndi_sources().and_then(|sources| {
                serde_json::to_value(sources).map_err(|error| error.to_string())
            })
        } else if method == "resolveCaptureStart" {
            capture_commands::resolve_capture_start(self, state, &args)
        } else if method == "readCaptureStreamKey" {
            capture_commands::read_capture_stream_key(self, state, &args)
        } else if method == "listOptionalCaptureCodecs" {
            if !args.is_empty() {
                return Err("Listing capture codecs takes no arguments.".into());
            }
            capture::encoders::optional_codecs()
                .and_then(|codecs| serde_json::to_value(codecs).map_err(|error| error.to_string()))
        } else if method == "startCaptureResolved" {
            capture_commands::start_capture_resolved(self, state, &args)
        } else if method == "listAudioOutputDevices" {
            native_audio::list_output_devices()
        } else if method == "listCameraDevices" {
            camera_devices::list_devices().and_then(|devices| {
                serde_json::to_value(devices).map_err(|error| error.to_string())
            })
        } else if method == "listCameraFormats" {
            let [device] = args.as_slice() else {
                return Err("Listing camera formats requires one device name.".into());
            };
            let device = device
                .as_str()
                .ok_or("Camera device name must be a string.")?;
            camera_devices::list_formats(device).and_then(|formats| {
                serde_json::to_value(formats).map_err(|error| error.to_string())
            })
        } else {
            bridge_invoke_inner(self, state, method, args)
        };
        if let Err(error) = &result {
            record_bridge_error(self, method, error);
        }
        result
    }

    pub fn program_video_clocks(&self) -> Result<Value, String> {
        self.state::<AppState>()
            .output_playback
            .lock()
            .map_err(|_| "Output playback state is unavailable.".to_string())?
            .program_clocks()
    }

    pub fn align_preview_video(&self, clocks: Value) -> Result<(), String> {
        self.state::<AppState>()
            .output_playback
            .lock()
            .map_err(|_| "Output playback state is unavailable.".to_string())?
            .align_preview(clocks)
    }

    /// Direct compositor access for native UI consumers. Pixels remain straight-alpha BGRA8.
    /// `restart` drops the transition state of an output that another source showed until now. The answer also
    /// tells whether a video or input in the frame still waits for its first picture.
    pub fn render_output_bgra_frame(
        &self,
        source_screen_id: &str,
        width: u32,
        height: u32,
        paint_delay: std::time::Duration,
        restart: bool,
    ) -> Result<(Arc<native_compositor::NativeFrame>, bool), String> {
        render_native_output_bgra_frame_impl(
            self.state::<AppState>(),
            source_screen_id,
            width,
            height,
            paint_delay,
            restart,
        )
    }

    pub fn list_audio_input_devices(&self) -> Result<Value, String> {
        native_audio::inputs::list_devices()
    }

    pub fn list_ndi_sources(&self) -> Result<Vec<ndi_input::NdiSource>, String> {
        ndi_input::discover_with(&ndi_find_options::from_settings(
            &settings::normalize_general_settings_value(&read_settings(self)?["generalSettings"]),
        ))
    }

    pub fn render_ndi_input_frame(&self, source: ndi_input::NdiSource) -> Result<Vec<u8>, String> {
        ndi_input::preview_packet(source)
    }
}
