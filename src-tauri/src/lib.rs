use hoster_core::profile::CustomizationProfile;

#[tauri::command]
fn get_customization_profile() -> CustomizationProfile {
    CustomizationProfile::default_dark_sticker()
}

pub fn run() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![get_customization_profile])
        .run(tauri::generate_context!())
        .expect("failed to run MicUp Hoster");
}
