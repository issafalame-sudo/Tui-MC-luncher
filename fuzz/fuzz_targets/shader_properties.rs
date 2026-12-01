#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    tui_mc_core::fuzzing::run("shader_properties", data);
});
