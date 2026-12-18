use super::*;
use crate::Host;

pub(super) fn run(app: &Host, state: &AppState, args: &[Value]) -> Result<Value, String> {
    if !cfg!(any(windows, target_os = "macos")) {
        return Err(
            "PowerPoint image import requires Microsoft PowerPoint installed on Windows or macOS."
                .into(),
        );
    }
    let path = active_workspace(state, argument(args, 0)?)?;
    let library = argument(args, 1)?;
    let library = library
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or("A destination library is required.")?;
    let expected_revision = expected_workspace_revision(args, 2)?;
    {
        let mut io = lock_workspace_io(state)?;
        io.require_revision(&path, expected_revision)?;
        powerpoint_import::require_library(&workspace::shared_workspace(&path)?, library)?;
    }
    let dialog = FileDialog::new()
        .set_title("Import PowerPoint as images")
        .add_filter("PowerPoint", &["ppt", "pptx", "pps", "ppsx"]);
    let import =
        match portable_bundle_commands::external_selection(&path, library, args, 3, dialog)? {
            portable_bundle_commands::ExternalSelection::Ready(import) => import,
            portable_bundle_commands::ExternalSelection::Answer(response) => return Ok(response),
        };
    if import.reuse {
        let mut io = lock_workspace_io(state)?;
        io.require_revision(&path, expected_revision)?;
        return Ok(
            json!({"canceled":false,"unchanged":true,"revision":expected_revision,"itemId":import.id}),
        );
    }
    let mut directory = powerpoint_import::ImportDirectory::create(&path)?;
    let images = app
        .state::<external_presentation::ExternalPresentationService>()
        .export_images(
            &import.source,
            &directory.path,
            (1920, 1080),
            std::sync::Arc::new(|_, _| true),
        )?;
    let mut io = lock_workspace_io(state)?;
    io.require_revision(&path, expected_revision)?;
    let before = workspace::shared_workspace(&path)?;
    let (saved, item_id) =
        powerpoint_import::insert_images(&path, library, &import, &directory, &images)?;
    directory.commit();
    let mut response = json!({"canceled":false,"revision":io.advance_revision(&path),
        "itemId":item_id,"slideCount":images.slides.len(),"hiddenSlideCount":images.hidden_slide_count});
    crate::answer_workspace(&mut response, Some(before), true, &saved);
    Ok(response)
}
