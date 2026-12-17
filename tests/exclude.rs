use flux_audio::exclude::is_excluded_stream;

#[test]
fn voice_chat_apps_and_call_roles_are_excluded() {
    assert!(is_excluded_stream(Some("Discord"), Some("Discord"), None));
    assert!(is_excluded_stream(None, Some("DiscordPTB"), None));
    assert!(is_excluded_stream(Some("Discord Canary"), None, None));
    assert!(is_excluded_stream(Some("WEBRTC VoiceEngine"), None, None));
    assert!(is_excluded_stream(Some("ZOOM VoiceEngine"), Some("zoom"), None));
    assert!(is_excluded_stream(Some("Vesktop"), Some("electron"), None));
    assert!(is_excluded_stream(Some("vesktop"), Some("vesktop"), Some("Music")));
    assert!(is_excluded_stream(Some("Equibop"), None, None));
    assert!(is_excluded_stream(Some("legcord"), None, None));
    assert!(is_excluded_stream(Some("WebCord"), None, None));
    assert!(is_excluded_stream(Some("Teams for Linux"), Some("teams-for-linux"), None));
    assert!(is_excluded_stream(Some("GNOME Calls"), Some("gnome-calls"), Some("Communication")));
    assert!(is_excluded_stream(Some("softphone"), None, Some("phone")));
}

#[test]
fn other_apps_are_not() {
    assert!(!is_excluded_stream(Some("Firefox"), Some("firefox"), None));
    assert!(!is_excluded_stream(Some("Chromium"), Some("chrome"), None));
    assert!(!is_excluded_stream(Some("Telegram Desktop"), Some("telegram-desktop"), Some("Game")));
    assert!(!is_excluded_stream(Some("Spotify"), Some("spotify"), Some("Music")));
    assert!(!is_excluded_stream(Some("OBS"), Some("obs"), None));
    assert!(!is_excluded_stream(Some("discord-rpc-bridge"), None, None));
    assert!(!is_excluded_stream(Some("electron"), Some("electron"), None));
    assert!(!is_excluded_stream(None, None, None));
    assert!(!is_excluded_stream(Some(""), Some(""), Some("")));
}
