fn main() {
    if let Err(e) = native::window::main(std::env::args().skip(1)) {
        eprintln!("native: {e}");
        std::process::exit(1);
    }
}
