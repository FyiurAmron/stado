use std::{env, path::PathBuf, process::ExitCode};

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1).peekable();
    let mut joined = Vec::new();
    while args.next_if(|arg| arg == "--join").is_some() {
        if let Some(path) = args.next() {
            joined.push(PathBuf::from(path));
        }
    }
    let (Some(exe), Some(out), None) = (args.next(), args.next(), args.next()) else {
        eprintln!("usage: stado [--join OTHER.EXE]... PROGRAM.EXE OUTDIR");
        eprintln!("--join is experimental; see docs/join.md");
        return ExitCode::from(2);
    };
    let result = if joined.is_empty() {
        stado::generate(exe.as_ref(), out.as_ref())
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
