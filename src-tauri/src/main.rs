fn main() {
    if let Err(error) = hello_computer_desktop_lib::run() {
        eprintln!("hello-computer desktop failed: {error}");
        std::process::exit(1);
    }
}
