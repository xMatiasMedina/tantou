fn main() {
    // The icon is compiled into the program; without this a changed icon keeps the old one.
    println!("cargo:rerun-if-changed=icons/icon.ico");
    tauri_build::build()
}
