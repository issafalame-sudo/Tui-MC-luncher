#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    tui_mc_core::fuzzing::run("mrpack_archive", data);
});
