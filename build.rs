// Compiles csrc/pipewire.c, the flat C interface over libpipewire, and links libpipewire.

fn main() {
    println!("cargo::rerun-if-changed=csrc/pipewire.c");
    let pipewire = pkg_config::Config::new()
        .atleast_version("1.0")
        .probe("libpipewire-0.3")
        .unwrap_or_else(|e| panic!("libpipewire-0.3 not found through pkg-config: {e}"));
    cc::Build::new()
        .file("csrc/pipewire.c")
        .includes(&pipewire.include_paths)
        .std("gnu11")
        .warnings(true)
        .compile("flux_pipewire");
}
