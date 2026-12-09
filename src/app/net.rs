//! # Net module
//!
//! [`NetModule`], the net module of the [`remote`](crate::app::remote)
//! catalogue: io-free-hosts' blocking net module, which decides each
//! connection's proxy and TLS from the backend's [`NetView`], or in the
//! tests a script answering canned responses.

use std::future::Future;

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
pub enum NetModule<'a> {
    /// io-free-hosts' blocking net module, over real sockets.
    Std(NetHostStd<'a>),
    /// A script answering canned responses, for the tests.
    #[cfg(test)]
    Script(Script),
}

/// Built from the backend's view.
impl<'a> app::Module<'a> for NetModule<'a> {
    type Vocab = Net;
    type View = &'a NetView;

    fn new(view: &'a NetView) -> Self {
        Self::Std(NetHostStd::new(view))
    }
}

/// Serves io-free's network group through the host or the script, the
/// host answering each `NetConnect` through its front, the decision
/// coroutine choosing the proxy.
impl<'a, V> Serve<Net, V> for NetModule<'a>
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
    ) -> Result<impl Future<Output = <V as Vocab>::Output<'static>> + use<'a, V>, NetYield> {
        match self {
            Self::Std(host) => Serve::<Net, V>::front(host, io, ask),
            #[cfg(test)]
            Self::Script(_) => Err(ask),
        }
    }
}

/// The module `app!` reads.
pub type Module<'a> = NetModule<'a>;

/// Its slot.
pub type Slot = slot::Net;
