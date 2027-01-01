//! Tests that open a real window. macOS allows one on the process's first thread only, and the test runner gives each
//! test a thread of its own. There the test program is linked to start at `kb_window_test_main`
//! (scripts/test-windows-macos.sh), which runs the test runner beside the first thread and lends that one to the tests.
use gpui::App;

/// Runs a test's whole body where windows may be opened.
#[cfg(not(target_os = "macos"))]
pub fn on_main(test: impl FnOnce() + Send + 'static) {
    test()
}

/// The last thing a window test does: only one that got through everything comes here.
#[cfg(not(target_os = "macos"))]
pub fn finish(cx: &mut App) {
    cx.quit()
}

#[cfg(target_os = "macos")]
pub use mac::{finish, on_main};

#[cfg(target_os = "macos")]
mod mac {
    use super::App;
    use std::ffi::{c_char, c_int};
    use std::sync::{Mutex, OnceLock, mpsc};

    type Job = Box<dyn FnOnce() + Send>;
    static FIRST: OnceLock<Mutex<mpsc::Sender<Job>>> = OnceLock::new();

    pub fn on_main(test: impl FnOnce() + Send + 'static) {
        let first = FIRST.get().expect("window tests on macOS are started by scripts/test-windows-macos.sh");
        first.lock().unwrap().send(Box::new(test)).unwrap();
        // The app ends the process when it quits; a panic there does too.
        loop {
            std::thread::park();
        }
    }

    pub fn finish(_: &mut App) {
        println!("window test passed");
        std::process::exit(0)
    }

    /// The program's start, with the runner's own on a second thread.
    #[unsafe(no_mangle)]
    extern "C" fn kb_window_test_main(argc: c_int, argv: *const *const c_char) -> c_int {
        let sym = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"main".as_ptr()) };
        assert!(!sym.is_null(), "missing main symbol");
        let c_main: unsafe extern "C" fn(c_int, *const *const c_char) -> c_int =
            unsafe { std::mem::transmute(sym) };
        let (send, jobs) = mpsc::channel::<Job>();
        let _ = FIRST.set(Mutex::new(send));
        let argv = argv as usize;
        std::thread::spawn(move || std::process::exit(unsafe { c_main(argc, argv as *const *const c_char) }));
        while let Ok(job) = jobs.recv() {
            job();
        }
        0
    }
}
