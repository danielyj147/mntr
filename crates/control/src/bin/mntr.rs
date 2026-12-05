use std::process::ExitCode;

const SIGPIPE: i32 = 13;
const SIG_DFL: usize = 0;

unsafe extern "C" {
    fn signal(signal: i32, handler: usize) -> usize;
}

fn main() -> ExitCode {
    unsafe { signal(SIGPIPE, SIG_DFL) };
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match mntr_control::cli::run(&arguments) {
        Ok(()) => ExitCode::SUCCESS,
        Err(problem) => {
            eprintln!("mntr: {problem}");
            ExitCode::FAILURE
        }
    }
}
