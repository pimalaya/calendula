//! # Local catalogue
//!
//! The catalogue of what runs on this machine: loading the configuration
//! (files and environment), running the secret commands, which may prompt
//! on the terminal, and reading and writing a vdir store, whose writes draw
//! random file names.

io_free::app! {
    fs: io_free_hosts::fs::std;
    env: io_free_hosts::env::std;
    process: io_free_hosts::process::std;
    random: io_free_hosts::random;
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
