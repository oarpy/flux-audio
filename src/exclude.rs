//! Streams that stay off the sink: voice chat apps and call roles, so a screen share does not echo the call.

const VOICE_APPS: [&str; 12] = [
    "discord",
    "discordptb",
    "discordcanary",
    "vesktop",
    "equibop",
    "legcord",
    "armcord",
    "webcord",
    "zoom",
    "teamsforlinux",
    "webrtcvoiceengine",
    "zoomvoiceengine",
];

/// Lowercase ASCII letters and digits only, so "Discord Canary" and "teams-for-linux" compare plainly.
pub fn normalize_name(value: Option<&str>) -> String {
    value.unwrap_or("").bytes().filter(u8::is_ascii_alphanumeric).map(|b| char::from(b.to_ascii_lowercase())).collect()
}

pub fn is_voice_app(value: Option<&str>) -> bool {
    let name = normalize_name(value);
    !name.is_empty() && VOICE_APPS.contains(&name.as_str())
}

pub fn is_call_role(role: Option<&str>) -> bool {
    let r = normalize_name(role);
    r == "communication" || r == "phone"
}

pub fn is_excluded_stream(app_name: Option<&str>, binary: Option<&str>, role: Option<&str>) -> bool {
    is_voice_app(app_name) || is_voice_app(binary) || is_call_role(role)
}
