//! UniFFI surface for the Android app. Placeholder until the bindings land.

uniffi::setup_scaffolding!();

/// Version of the core this binding was built from.
#[uniffi::export]
pub fn core_version() -> String {
    mwri_drop_core::VERSION.to_string()
}
