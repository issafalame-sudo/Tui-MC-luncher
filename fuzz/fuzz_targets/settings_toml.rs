#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    tui_mc_core::fuzzing::run("settings_toml", data);
});
