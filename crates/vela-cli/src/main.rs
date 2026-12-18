fn main() -> std::process::ExitCode {
    std::process::ExitCode::from(vela_cli::run(std::env::args_os().skip(1)) as u8)
}
