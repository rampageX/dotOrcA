#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(any(windows, test))]
mod bridge;

#[cfg(windows)]
extern "C" {
    fn orca_cui_run() -> i32;
    fn orca_cui_self_test() -> i32;
    fn orca_shell_shutdown();
    fn orca_review_save_error();
}

#[cfg(windows)]
fn main() {
    // SAFETY: the CUI entry points run synchronously on this UI thread.
    let result = unsafe {
        if std::env::args_os()
            .nth(1)
            .is_some_and(|arg| arg == "--self-test")
        {
            orca_cui_self_test()
        } else {
            orca_cui_run()
        }
    };
    if result==0{
        if let Err(error)=bridge::shutdown_persist(){
            eprintln!("Retained tasks: {error}");
            unsafe{orca_review_save_error();}
        }
    }else{bridge::shutdown();}
    // Keep the portable-instance lock until the Rust queue has shut down.
    unsafe { orca_shell_shutdown() };
    if result != 0 {
        std::process::exit(result);
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("The dotOrcA GUI requires Windows.");
}
