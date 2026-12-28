#![windows_subsystem = "windows"]

fn main() {
    let (host, events) = match deck_plugin_sdk::connect() {
        Ok(c) => c,
        Err(e) => return deck_plugin_sdk::log(&format!("connect failed: {e:#}")),
    };
    match soomfon_app_volume::win::CoreAudio::new() {
        Ok(audio) => soomfon_app_volume::run(events, host, audio),
        Err(e) => deck_plugin_sdk::log(&format!("audio unavailable: {e}")),
    }
}
