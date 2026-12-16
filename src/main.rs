use overtop::{cli, runtime, ui};
use std::io::{self, Write};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let result = match args.as_slice() {
        [] => ui::run(),
        [cmd] if cmd == "daemon" => runtime::daemon(),
        _ => cli::run(&args).and_then(|text| match writeln!(io::stdout().lock(), "{text}") {
            Err(e) if e.kind() != io::ErrorKind::BrokenPipe => Err(e.to_string()),
            _ => Ok(()),
        }),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let error = if args.iter().any(|a| a == "--json") {
                cli::error(&e)
            } else {
                format!(
                    "overtop: {}",
                    e.chars().filter(|c| !c.is_control()).collect::<String>()
                )
            };
            let _ = writeln!(io::stderr(), "{error}");
            ExitCode::FAILURE
        }
    }
}
