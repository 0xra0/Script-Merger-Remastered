use std::process::ExitCode;

#[cfg(unix)]
unsafe extern "C" {
    fn signal(signal: i32, handler: extern "C" fn(i32)) -> *const ();
}

#[cfg(unix)]
extern "C" fn handle_interrupt(_signal: i32) {
    wscompiler_core::cancel_process();
}

#[cfg(unix)]
fn install_interrupt_handler() {
    unsafe {
        let _ = signal(2, handle_interrupt);
    }
}

#[cfg(windows)]
#[link(name = "Kernel32")]
unsafe extern "system" {
    fn SetConsoleCtrlHandler(
        handler: Option<unsafe extern "system" fn(u32) -> i32>,
        add: i32,
    ) -> i32;
}

#[cfg(windows)]
unsafe extern "system" fn handle_console_control(control: u32) -> i32 {
    if control == 0 || control == 1 {
        wscompiler_core::cancel_process();
        1
    } else {
        0
    }
}

#[cfg(windows)]
fn install_interrupt_handler() {
    unsafe {
        let _ = SetConsoleCtrlHandler(Some(handle_console_control), 1);
    }
}

#[cfg(not(any(unix, windows)))]
fn install_interrupt_handler() {}

fn main() -> ExitCode {
    install_interrupt_handler();
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let result = wscompiler_cli::run(&arguments);
    for line in result.stdout {
        println!("{line}");
    }
    for line in result.stderr {
        eprintln!("{line}");
    }
    ExitCode::from(result.exit_code.clamp(0, 255) as u8)
}
