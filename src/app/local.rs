//! # Local catalogue
//!
//! The catalogue of what runs on this machine: loading the configuration
//! (files and environment), running the secret commands, which may prompt
//! on the terminal, and reading and writing a vdir store, whose writes draw
//! random file names.

use io_free::app;

app! {
    fs: io_fs_std;
    env: io_env_std;
    process: io_process_std;
    random: io_random_std;
}

impl App<'static> {
    /// The local catalogue, lending the terminal to a secret command when
    /// there is one.
    pub fn local() -> Self {
        let mut app = Self::new(&());
        app.modules.process.terminal = true;
        app
    }
}
