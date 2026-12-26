use hoster_core::profile::{
    BoothAction, CustomizationProfile, ProfileValidationError, REQUIRED_THEME_TOKENS,
};

#[test]
fn hc09_default_dark_sticker_profile_is_complete_and_valid() {
    let profile = CustomizationProfile::default_dark_sticker();
    assert_eq!(profile.validate(), Ok(()));

    // Brand invariants aligned with ../server/docs/BRANDING_GUIDE.md
    assert_eq!(
        profile.theme.css_vars.get("--color-bg").map(String::as_str),
        Some("#0b0b10")
    );
    assert_eq!(
        profile
            .theme
            .css_vars
            .get("--color-accent")
            .map(String::as_str),
        Some("#f5c842")
    );
    assert_eq!(
        profile
            .theme
            .css_vars
            .get("--color-chorus")
            .map(String::as_str),
        Some("#2ee6d6")
    );
    assert_eq!(
        profile
            .theme
            .css_vars
            .get("--border-width")
            .map(String::as_str),
        Some("2px")
    );
    assert_eq!(
        profile
            .theme
            .css_vars
            .get("--radius-card")
            .map(String::as_str),
        Some("6px")
    );

    // Dual-bus defaults
    assert_eq!(profile.transitions.fade_to_stage_ms, 2_000);
    assert_eq!(profile.transitions.fade_to_vibe_ms, 2_000);
    assert!((profile.transitions.target_lufs - (-14.0)).abs() < f32::EPSILON);
    assert!((profile.transitions.vibe_intermission_db - (-6.0)).abs() < f32::EPSILON);
    assert!((profile.transitions.silence_threshold_dbfs - (-45.0)).abs() < f32::EPSILON);
}

#[test]
fn hc09_profile_roundtrips_json_losslessly() {
    let original = CustomizationProfile::default_dark_sticker();
    let json = serde_json::to_string_pretty(&original).expect("serialize profile");
    let decoded: CustomizationProfile = serde_json::from_str(&json).expect("deserialize profile");
    assert_eq!(original, decoded);
    assert_eq!(decoded.validate(), Ok(()));
}

#[test]
fn hc09_validation_rejects_missing_tokens_or_duplicate_shortcuts() {
    let mut missing_token = CustomizationProfile::default_dark_sticker();
    let dropped = REQUIRED_THEME_TOKENS[0];
    missing_token.theme.css_vars.remove(dropped);
    assert_eq!(
        missing_token.validate(),
        Err(ProfileValidationError::MissingThemeToken(dropped))
    );

    let mut dup_shortcut = CustomizationProfile::default_dark_sticker();
    dup_shortcut.bindings.keyboard[1].shortcut = dup_shortcut.bindings.keyboard[0].shortcut.clone();
    assert!(matches!(
        dup_shortcut.validate(),
        Err(ProfileValidationError::DuplicateShortcut(_))
    ));

    let mut missing_action = CustomizationProfile::default_dark_sticker();
    missing_action
        .bindings
        .keyboard
        .retain(|b| b.action != BoothAction::DeferSingerThree);
    assert_eq!(
        missing_action.validate(),
        Err(ProfileValidationError::MissingRequiredAction(
            BoothAction::DeferSingerThree
        ))
    );

    let mut nan_weight = CustomizationProfile::default_dark_sticker();
    nan_weight.layout.queue_pane_weight = f32::NAN;
    assert_eq!(
        nan_weight.validate(),
        Err(ProfileValidationError::InvalidLayoutWeights)
    );

    let mut empty_shortcut = CustomizationProfile::default_dark_sticker();
    empty_shortcut.bindings.keyboard[0].shortcut = "   ".to_string();
    assert_eq!(
        empty_shortcut.validate(),
        Err(ProfileValidationError::EmptyShortcut)
    );

    let mut bad_midi = CustomizationProfile::default_dark_sticker();
    bad_midi.bindings.midi[0].number = 128;
    assert_eq!(
        bad_midi.validate(),
        Err(ProfileValidationError::InvalidMidiNumber(128))
    );

    let mut dup_midi = CustomizationProfile::default_dark_sticker();
    let dup = dup_midi.bindings.midi[0].clone();
    dup_midi.bindings.midi.push(dup);
    assert!(matches!(
        dup_midi.validate(),
        Err(ProfileValidationError::DuplicateMidiBinding { .. })
    ));

    let mut zero_ticker = CustomizationProfile::default_dark_sticker();
    zero_ticker.stage.ticker_interval_ms = 0;
    assert_eq!(
        zero_ticker.validate(),
        Err(ProfileValidationError::InvalidTickerInterval)
    );
}
