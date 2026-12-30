use std::{env, path::PathBuf, process::ExitCode};

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1).peekable();
    let mut joined = Vec::new();
    let mut drivers = Vec::new();
    while let Some(opt) = args.next_if(|arg| arg == "--join" || arg == "--driver") {
        if let Some(path) = args.next() {
            let paths = if opt == "--join" {
                &mut joined
            } else {
                &mut drivers
            };
            paths.push(PathBuf::from(path));
        }
    }
    let (Some(exe), Some(out), None) = (args.next(), args.next(), args.next()) else {
        eprintln!("usage: stado [--join OTHER.EXE | --driver FILE]... PROGRAM.EXE OUTDIR");
        eprintln!("--join is experimental; see docs/join.md");
        return ExitCode::from(2);
    };
    let result = if joined.is_empty() {
        stado::generate_with_drivers(exe.as_ref(), &drivers, out.as_ref())
    } else if !drivers.is_empty() {
        Err("cannot combine --driver and --join".into())
    } else {
        eprintln!("stado: --join is experimental; see docs/join.md");
        stado::generate_linked(exe.as_ref(), &joined, out.as_ref())
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("stado: {error}");
            ExitCode::FAILURE
        }
    }
}
