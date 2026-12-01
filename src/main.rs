#[cfg(target_os = "macos")]
mod desktop;
#[cfg(target_os = "macos")]
mod probe;

fn main() -> std::process::ExitCode {
    #[cfg(target_os = "macos")]
    {
        let result = if std::env::args_os().len() == 1 {
            desktop::run()
        } else {
            objc2::rc::autoreleasepool(|_| probe::run())
        };
        match result {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("AudioNote: {error}");
                std::process::ExitCode::FAILURE
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        eprintln!("AudioNote requires macOS 14.4 or later.");
        std::process::ExitCode::FAILURE
    }
}
