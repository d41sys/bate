use std::process::ExitCode;

fn main() -> ExitCode {
    if let Err(e) = native::window::main(std::env::args().skip(1)) {
        eprintln!("native: {e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
