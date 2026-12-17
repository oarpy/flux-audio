mod capture;
mod client;
mod daemon;
mod pw;

use std::process::ExitCode;

use flux_audio::visualizer_cli::{USAGE, VisualizerConfig, parse_visualizer_args};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args_os().map(|a| a.to_string_lossy().into_owned()).collect();
    ExitCode::from(run(&args) as u8)
}

fn run(args: &[String]) -> i32 {
    let cmd = args.get(1).map_or("", String::as_str);
    match cmd {
        "version" | "--version" => {
            println!("flux-audio {}", env!("CARGO_PKG_VERSION"));
            0
        }
        "daemon" => daemon::run(),
        "start" => match std::env::current_exe() {
            Ok(exe) => client::start_detached(&exe),
            Err(_) => 1,
        },
        "visualizer" => {
            let options = &args[2..];
            if options.iter().any(|a| a == "--help" || a == "-h") {
                print!("{USAGE}");
                return 0;
            }
            let mut cfg = VisualizerConfig::default();
            if let Err(error) = parse_visualizer_args(options, &mut cfg) {
                eprint!("flux-audio: {error}\n{USAGE}");
                return 64;
            }
            capture::run(cfg)
        }
        "ctl" if args.len() > 2 => {
            let line = args[2..].join(" ");
            let Some(reply) = client::request(&line) else {
                eprintln!("flux-audio: daemon is not running");
                return 2;
            };
            println!("{reply}");
            if reply.starts_with("ok") || reply.starts_with("set") { 0 } else { 1 }
        }
        _ => {
            eprintln!("usage: flux-audio daemon | start | ctl <command...> | visualizer [options] | version");
            64
        }
    }
}
