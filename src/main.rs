fn main() {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--print")) {
        let home = std::env::home_dir().expect("could not determine the home directory");
        std::process::exit(ai_quota::print::run(home));
    }
    ai_quota::app::run();
}
