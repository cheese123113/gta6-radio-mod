// The sound capture (sound/) is C++: PipeWire's own interface is made for C.
fn main() {
    println!("cargo:rerun-if-changed=sound");
    let pipewire = pkg_config::Config::new().cargo_metadata(false).probe("libpipewire-0.3").expect("PipeWire's headers are needed");
    let mut build = cc::Build::new();
    build.cpp(true).std("c++20").pic(true).opt_level(2).flag("-fvisibility=hidden").flag("-pthread").warnings_into_errors(true);
    build.include("sound").includes(pipewire.include_paths);
    for file in ["pipewire_audio", "personal", "tap"] {
        build.file(format!("sound/{file}.cpp"));
    }
    build.compile("radio_sound");
    // after the static part, for linkers that drop what nothing before them asked for
    pkg_config::probe_library("libpipewire-0.3").expect("found a moment ago");
}
