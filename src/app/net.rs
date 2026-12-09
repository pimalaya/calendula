//! # Net module
//!
//! [`NetModule`], the net module of the [`remote`](crate::app::remote)
//! catalogue: io-free-hosts' blocking net module, which decides each
//! connection's proxy and TLS from the backend's [`NetView`], or in the
//! tests a script answering canned responses.

use std::{future::Future, sync::Arc};

use io_free::{
    app::{self, Serve},
    buffer::HostBuffers,
    env::EnvGet,
    io::Io,
    net::{Net, NetIo, NetOpenIo, NetYield, datagram::DatagramIo, tls::NetTlsAccept},
    pump::Answer,
    slot,
    vocab::{Vocab, Yields},
};
use io_free_hosts::net::{std::NetHostStd, view::NetView};

#[cfg(test)]
use crate::http_script::Script;

/// What answers the network requests of a backend.
pub enum NetModule {
    /// io-free-hosts' blocking net module, over real sockets.
    Std(NetHostStd),
    /// A script answering canned responses, for the tests.
    #[cfg(test)]
    Script(Script),
}

/// Built from the backend's view.
impl app::Module<'_> for NetModule {
    type Vocab = Net;
    type View = Arc<NetView>;

    fn new(view: Arc<NetView>) -> Self {
        Self::Std(NetHostStd::new(view))
    }
}

/// Serves io-free's network group through the host or the script, the
/// host answering each `NetConnect` through its front, the decision
/// coroutine choosing the proxy.
impl<V> Serve<Net, V> for NetModule
where
    V: NetIo + NetOpenIo + DatagramIo + Yields<NetTlsAccept> + Yields<EnvGet>,
{
    fn serve<B: HostBuffers>(&mut self, ask: NetYield, answer: Answer<'_, V, B>) {
        match self {
            Self::Std(host) => Serve::<Net, V>::serve(host, ask, answer),
            #[cfg(test)]
            Self::Script(script) => script.answer(ask, answer),
        }
    }

    fn front(
        &self,
        io: Io<V>,
        ask: NetYield,
    ) -> Result<impl Future<Output = <V as Vocab>::Output<'static>> + use<V>, NetYield> {
        match self {
            Self::Std(host) => Serve::<Net, V>::front(host, io, ask),
            #[cfg(test)]
            Self::Script(_) => Err(ask),
        }
    }
}

/// The module `app!` reads.
pub type Module<'a> = NetModule;

/// Its slot.
pub type Slot = slot::Net;
