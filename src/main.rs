#[cfg(not(unix))]
compile_error!("usr-tmpfiles supports Unix-like platforms only");

#[cfg(unix)]
use std::env;
#[cfg(unix)]
use std::process::ExitCode;

#[cfg(unix)]
fn main() -> ExitCode {
    let mut args = env::args_os();
    let _program = args.next();
    match (args.next().as_deref(), args.next()) {
        (None, None) => {
            usr_tmpfiles::run_gate();
            ExitCode::SUCCESS
        }
        (Some(arg), None) if arg == "--clean" => {
            usr_tmpfiles::run_clean();
            ExitCode::SUCCESS
        }
        (Some(arg), None) if arg == "--dry-run" => {
            usr_tmpfiles::run_dry_run();
            ExitCode::SUCCESS
        }
        (Some(arg), None) if arg == "--help" || arg == "-h" => {
            print!("{}", usr_tmpfiles::help());
            ExitCode::SUCCESS
        }
        (Some(arg), None) if arg == "--version" => {
            println!("usr-tmpfiles {}", usr_tmpfiles::version());
            ExitCode::SUCCESS
        }
        _ => {
            eprint!("{}", usr_tmpfiles::help());
            ExitCode::from(2)
        }
    }
}
