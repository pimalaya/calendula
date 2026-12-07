//! Creates a pimdir store at the given root holding the given calendars,
//! each with one closed round of the source `caldav`, as calendula's tests
//! seed theirs; `drain` applies the queued writes as that source would.
//!
//! Usage: `seed-pimdir ROOT CALENDAR...` or `seed-pimdir drain ROOT`

use std::{env, fs};

use io_pimdir::{
    change::PimdirWriteOp,
    client::PimdirStore,
    collection::{PimdirCheckpoint, PimdirCollectionId, PimdirScope},
};

fn main() {
    let mut args = env::args().skip(1);
    let first = args.next().expect("usage: seed-pimdir ROOT CALENDAR...");

    if first == "drain" {
        let root = args.next().expect("usage: seed-pimdir drain ROOT");
        let mut owner = PimdirStore::open(&root)
            .unwrap()
            .for_source("caldav")
            .unwrap();
        owner.drain().unwrap();
        return;
    }

    fs::create_dir_all(&first).unwrap();


    for calendar in args {
        let store = PimdirStore::open(&first).unwrap();
        store.ensure_collection(&calendar, "text/calendar").unwrap();
        store
            .for_source("caldav")
            .unwrap()
            .write(vec![
                PimdirWriteOp::OpenRound {
                    collection: PimdirCollectionId(calendar.clone()),
                    scope: PimdirScope::unbounded(),
                    band: false,
                },
                PimdirWriteOp::CloseRound {
                    collection: PimdirCollectionId(calendar.clone()),
                    coverage: PimdirScope::unbounded(),
                    checkpoint: Some(PimdirCheckpoint(b"0".to_vec())),
                },
            ])
            .unwrap();
    }
}
