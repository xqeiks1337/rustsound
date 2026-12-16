use std::{env, fs, path::PathBuf};

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let fonts = PathBuf::from("assets/fonts");
    println!("cargo:rerun-if-changed=assets/fonts");
    for name in [
        "Inter-Regular.ttf",
        "Inter-Medium.ttf",
        "Inter-SemiBold.ttf",
        "Inter-Bold.ttf",
        "Manrope-Regular.ttf",
        "Manrope-SemiBold.ttf",
        "Manrope-Bold.ttf",
        "Onest-Regular.ttf",
        "Onest-SemiBold.ttf",
        "Onest-Bold.ttf",
    ] {
        let data = match fs::read(fonts.join(name)) {
            Ok(data) => data,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => panic!("Unable to read optional font {name}: {e}"),
        };
        fs::write(out.join(name), data).expect("write optional font asset");
    }
}
