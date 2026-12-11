//! Bristle: scans the machine and proposes what to delete to free disk space; also shows which
//! programs use the most RAM and closes the ones you pick. Opens a window by default;
//! `scan` and `ram` work in the terminal (handy on servers without a desktop).

mod admin;
mod ajustes;
mod borrar;
mod escaneo;
mod instalar;
mod integraciones;
mod logo;
mod mcp;
mod programas;
mod ram;
mod reglas;
mod terminal;
mod util;
mod update;
mod ventana;

use std::path::PathBuf;

use util::VERSION;

fn main() {
    let mut dry_run = false;
    let mut positional: Vec<String> = Vec::new();
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "-h" | "--help" => return help(),
            "-V" | "--version" => return println!("bristle {VERSION}"),
            "-n" | "--dry-run" => dry_run = true,
            a if a.starts_with('-') => {
                eprintln!("error: unknown option '{a}'\n");
                help();
                std::process::exit(2);
            }
            _ => positional.push(arg),
        }
    }
    // Pilas grandes: el escaneo baja recursivamente por carpetas muy anidadas.
    let _ = rayon::ThreadPoolBuilder::new().stack_size(32 * 1024 * 1024).build_global();
    let mut args = positional.into_iter();
    let command = args.next();
    let rest: Vec<String> = args.collect();

    match command.as_deref() {
        Some("scan") => terminal::disco(rest.into_iter().map(PathBuf::from).collect(), dry_run),
        Some("install") => resultado(instalar::instalar()),
        Some("uninstall") => resultado(instalar::desinstalar()),
        Some("ram") => terminal::ram(rest.first().map(String::as_str), dry_run),
        Some("mcp") => mcp::servir(),
        // Lo abre el modo MCP para que la persona confirme un borrado: no es para usarlo a mano.
        Some("confirm") => mcp::confirmar(),
        None | Some("gui") => {
            let tab_ram = rest.first().is_some_and(|a| a == "ram");
            if !has_display() {
                eprintln!("No display found: running in the terminal. Use `bristle scan` or `bristle ram`.\n");
                return terminal::disco(Vec::new(), dry_run);
            }
            release_console();
            if let Err(e) = ventana::abrir(tab_ram) {
                eprintln!("error: could not open the window ({e}). Try `bristle scan`.");
                std::process::exit(1);
            }
        }
        Some(other) => {
            eprintln!("error: unknown command '{other}'\n");
            help();
            std::process::exit(2);
        }
    }
}

fn resultado(r: Result<String, String>) {
    match r {
        Ok(m) => println!("{m}"),
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    }
}

fn help() {
    println!(
        "bristle {VERSION} — scan the machine and propose what to delete; see what uses your RAM.

USAGE:
    bristle [COMMAND] [OPTIONS]

COMMANDS:
    gui [ram]          Open the window (default). `gui ram` opens the RAM tab
    scan [PATH...]     Scan all disks (or only PATH...) in the terminal and ask what to delete
    install            Install this program on your computer (Start menu / Applications / launcher)
    uninstall          Remove the installed copy
    ram [NAME]         List the programs using the most RAM and ask which to close
                       (NAME: only programs whose name contains it)
    mcp                Run as an MCP server over stdio, so an AI assistant can scan and propose
                       deletions. Deleting always needs your OK in a Bristle window

OPTIONS:
    -n, --dry-run      Only list: never delete or close anything
    -h, --help         Print help
    -V, --version      Print version

EXAMPLES:
    bristle                       open the window
    bristle scan --dry-run        see what could be freed, without deleting
    bristle scan ~/dev            scan only ~/dev
    bristle ram chrome            RAM used by programs called *chrome*
    claude mcp add bristle -- bristle mcp   connect Bristle to Claude Code

Bristle never deletes or closes anything without asking, and never touches the operating system."
    );
}

/// On Linux without a desktop (a server over SSH) there is nowhere to open a window.
fn has_display() -> bool {
    if cfg!(all(unix, not(target_os = "macos"))) {
        std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some()
    } else {
        true
    }
}

/// On Windows, if Bristle was started by double-click, close the black console behind the
/// window. If it was started from a terminal, leave that alone.
#[cfg(windows)]
fn release_console() {
    unsafe extern "system" {
        fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
        fn FreeConsole() -> i32;
    }
    let mut list = [0u32; 2];
    // SAFETY: kernel32 calls that do not touch Rust memory; `list` outlives the call.
    unsafe {
        if GetConsoleProcessList(list.as_mut_ptr(), 2) == 1 {
            FreeConsole();
        }
    }
}

#[cfg(not(windows))]
fn release_console() {}
