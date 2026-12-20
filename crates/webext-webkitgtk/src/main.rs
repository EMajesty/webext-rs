use std::path::PathBuf;

fn main() {
    let mut args = std::env::args().skip(1);
    let mut profile_dir = std::env::temp_dir().join("webext-webkitgtk-profile");
    let mut ext_path: Option<PathBuf> = None;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--profile" => {
                if let Some(p) = args.next() {
                    profile_dir = PathBuf::from(p);
                }
            }
            "--load-extension" => {
                if let Some(p) = args.next() {
                    ext_path = Some(PathBuf::from(p));
                }
            }
            _ => {}
        }
    }

    #[cfg(feature = "gtk4-webkit6")]
    {
        webext_webkitgtk::gtk_app::run_gtk_browser(profile_dir, ext_path);
    }

    #[cfg(not(feature = "gtk4-webkit6"))]
    {
        eprintln!(
            "webext-webkitgtk was built without the 'gtk4-webkit6' GUI feature.\n\
             Profile: {}\n\
             Extension: {:?}\n\
             To launch the GTK4 + WebKitGTK 6.0 GUI browser, enter the Nix dev shell:\n\
               nix develop .#webkitgtk\n\
               cargo run -p webext-webkitgtk --features gtk4-webkit6 -- --load-extension <path>",
            profile_dir.display(),
            ext_path
        );
    }
}
