//! A loopback server that accepts every connection and never writes a
//! byte, for the cases of a server gone silent.
//!
//! Usage: `silent ADDR`

use std::{env, net::TcpListener, thread, time::Duration};

fn main() {
    let addr = env::args().nth(1).expect("usage: silent ADDR");
    let listener = TcpListener::bind(&addr).unwrap();
    let mut held = Vec::new();

    for stream in listener.incoming() {
        held.push(stream.unwrap());
        thread::sleep(Duration::from_millis(1));
    }
}
