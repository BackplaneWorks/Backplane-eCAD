//! What a person has set in the editor, kept between sessions beside their choice of colours.

/// Nothing, when there is no such file yet or it cannot be read.
pub(super) fn load(name: &str) -> serde_json::Value {
    // Tests do not depend on what is set on the computer.
    if cfg!(test) {
        return serde_json::Value::Null;
    }
    crate::theme::settings_file(&format!("{name}.json")).and_then(|f| std::fs::read(f).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}
/// A setting that cannot be kept is no reason to stop what is being done.
pub(super) fn save(name: &str, value: &serde_json::Value) {
    if cfg!(test) {
        return;
    }
    let Some(file) = crate::theme::settings_file(&format!("{name}.json")) else { return };
    if let Some(folder) = file.parent() {
        let _ = std::fs::create_dir_all(folder);
    }
    let _ = crate::engine::write_atomic(&file, value.to_string().as_bytes());
}
