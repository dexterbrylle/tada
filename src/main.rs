fn main() {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--print")) {
        let Some(home) = ai_quota::app::home() else {
            eprintln!("AI Quota requires HOME");
            std::process::exit(1);
        };
        std::process::exit(ai_quota::print::run(home));
    }
    ai_quota::app::run();
}
