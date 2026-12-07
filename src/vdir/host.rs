//! # Vdir host
//!
//! The io-free host calendula runs io-vdir's coroutines on:
//! pimalaya-stream's [`FsHost`] answering their filesystem requests,
//! beside the root of the store.
//!
//! It implements io-vdir's [`VdirClient`], so the commands and the backend
//! call the operations as methods. Each sync is flushed, so a write
//! reported done is on stable storage, and each write draws fresh random
//! bytes for its file names.

use std::pin::pin;

use io_free::{
    buffer::ReadBufferNone,
    fs::Fs,
    pump::{Pump, PumpState},
};
use io_vdir::{
    client::{VdirClient, VdirClientError},
    item::VdirRandom,
    path::VdirPath,
};
use pimalaya_stream::fs::FsHost;

/// The filesystem of one vdir store over calendula's own host.
pub struct VdirHost {
    /// The directory the collections are listed under.
    pub root: VdirPath,
    fs: FsHost,
}

impl VdirHost {
    /// A host over the store rooted at `root`. Nothing is read yet.
    pub fn new(root: impl Into<VdirPath>) -> Self {
        Self {
            root: root.into(),
            fs: FsHost::new(),
        }
    }
}

impl VdirClient for VdirHost {
    fn run<F, T, E>(&mut self, coroutine: F) -> Result<T, VdirClientError>
    where
        F: Future<Output = Result<T, E>>,
        VdirClientError: From<E>,
    {
        let coroutine = pin!(coroutine);
        let mut pump = Pump::<Fs, _, _>::new(coroutine, ReadBufferNone::default());

        let output = loop {
            match pump.resume() {
                PumpState::Yielded { request, answer } => self.fs.answer(request, answer),
                PumpState::Complete(output) => break output,
            }
        };

        Ok(output?)
    }

    fn root(&self) -> &VdirPath {
        &self.root
    }

    fn random(&mut self) -> Result<VdirRandom, VdirClientError> {
        let mut random = VdirRandom {
            tmp: [0; _],
            id: [0; _],
        };

        getrandom::fill(&mut random.tmp)
            .and_then(|()| getrandom::fill(&mut random.id))
            .map_err(|err| VdirClientError::Random(Box::new(err)))?;

        Ok(random)
    }
}
