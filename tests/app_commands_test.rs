use vimbatim::testing::*;

/// `AppState` saves its session as it goes, so point it away from the user's own data folder.
fn new_state() -> AppState {
    static TEMP_HOME: std::sync::Once = std::sync::Once::new();
    TEMP_HOME.call_once(|| {
        let dir = std::env::temp_dir().join("vimbatim-integration-test");
        std::fs::create_dir_all(&dir).unwrap();
        for var in ["HOME", "APPDATA"] {
            std::env::set_var(var, &dir);
        }
    });
    AppState::new()
}

#[test]
fn fake_document_failure_reaches_the_open_notification_flow() {
    let mut state = new_state();
    let repo = InMemoryDocumentRepository::failing(AppError::DocumentParse("bad zip".into()));
    let result = repo.load_document(std::path::Path::new("broken.docx"));
    state.complete_open_file("broken.docx".into(), result);

    assert!(state
        .notifications()
        .iter()
        .any(|notification| notification.message.contains("bad zip")));
}

#[test]
fn show_error_effect_creates_a_visible_notification() {
    let mut state = new_state();
    state.apply_effect(AppEffect::ShowError("save failed".into()));
    assert_eq!(state.notifications().len(), 1);
    assert_eq!(state.notifications()[0].message, "save failed");
    state.execute(AppCommand::ClearToast);
    assert!(state.notifications().is_empty());
}
