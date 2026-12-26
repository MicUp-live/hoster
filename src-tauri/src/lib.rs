pub mod keyring;

use hoster_core::profile::CustomizationProfile;

#[tauri::command]
fn get_customization_profile() -> CustomizationProfile {
    CustomizationProfile::default_dark_sticker()
}

#[tauri::command]
fn has_pat_configured() -> bool {
    matches!(keyring::load_pat(), Ok(Some(_)))
}

pub fn run() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            get_customization_profile,
            has_pat_configured
        ])
        .run(tauri::generate_context!())
        .expect("failed to run MicUp Hoster");
}
