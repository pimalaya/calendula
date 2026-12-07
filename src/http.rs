//! # HTTP host
//!
//! The io-free host calendula runs the coroutines of io-http, io-webdav,
//! io-jmap, io-gcal and io-msgraph on: io-http's [`HttpLayer`]
//! answering their [`Http`] requests over pimalaya-stream's [`NetHost`],
//! with the read buffers.
//!
//! The layer keeps one connection per origin, so a request on another
//! host than the configured one needs no client of its own.
//!
//! Each backend hands the host the context its client trait reads (the
//! credential, the session, the base URL, the user) and
//! implements that trait over [`HttpHost::pump`], so its adapter calls the
//! methods as before.
//!
//! The host follows no redirect itself: a 3xx comes back to the coroutine
//! unchanged, and a redirect the coroutine may follow is decided as the
//! coroutine proposes, the layer answering `HttpRedirectDecide`.

use std::{
    future::Future,
    pin::{Pin, pin},
    time::Duration,
};

use io_free::{
    buffer::{ReadBufferNone, ReadBuffers},
    io::Io,
    net::Net,
    pump::{Pump, PumpState},
};
use io_http::{
    coroutine::Http, layer::HttpLayer, rfc9112::read_headers::HTTP_DEFAULT_MAX_HEADERS_LEN,
};
use pimalaya_stream::{net::NetHost, proxy::Proxy, tls::Tls};

#[cfg(test)]
use crate::http_script::Script;
use crate::net::NET_TIMEOUT;

/// The size the read buffers start at, in octets.
const READ_BUFFER_SIZE: usize = 16 * 1024;

/// The size a read buffer may grow to, in octets: past the largest head.
///
/// A head too long fails in its coroutine before the buffer is full; a
/// body moves out as it is read and never needs it.
const READ_BUFFER_LIMIT: usize = 16 * HTTP_DEFAULT_MAX_HEADERS_LEN;

/// The network vocabulary token the layer runs with.
const NET: Io<Net> = Io::new();

/// The HTTP connections of one backend over calendula's own host, beside
/// the `context` its client trait reads.
pub struct HttpHost<C> {
    net: HttpNet,
    buffers: ReadBuffers,
    layer: HttpLayer,
    /// What the backend's client trait reads: its credential, its session,
    /// its base URL or its user.
    pub context: C,
}

/// What answers the network requests of the layer.
enum HttpNet {
    /// pimalaya-stream's host, over real sockets.
    Host(NetHost),
    /// A script answering canned responses, for the tests.
    #[cfg(test)]
    Script(Script),
}

impl<C> HttpHost<C> {
    /// A host opening its connections with `tls` and `proxy` as the
    /// requests need them, offering the ALPN protocols of `tls`.
    ///
    /// An empty ALPN list offers none. A read asking no deadline, the
    /// connect, the TLS handshake and each write wait [`NET_TIMEOUT`] at
    /// most. Nothing is sent yet.
    pub fn new(tls: Tls, proxy: Proxy, context: C) -> Self {
        Self::with_timeout(tls, proxy, context, Some(NET_TIMEOUT))
    }

    /// A host as [`HttpHost::new`] builds it, every read, connect,
    /// handshake and write waiting `read_timeout` at most.
    fn with_timeout(tls: Tls, proxy: Proxy, context: C, read_timeout: Option<Duration>) -> Self {
        let layer = layer(&tls);

        let mut net = NetHost::new(tls, proxy);
        net.set_read_timeout(read_timeout);
        net.set_connect_timeout(read_timeout);
        net.set_write_timeout(read_timeout);

        Self {
            net: HttpNet::Host(net),
            buffers: ReadBuffers::new(READ_BUFFER_SIZE, READ_BUFFER_LIMIT),
            layer,
            context,
        }
    }

    /// A host whose network is `script`, its idle connections reused
    /// unchecked so that each read takes the next canned response.
    #[cfg(test)]
    pub(crate) fn scripted(script: Script, context: C) -> Self {
        let mut layer = HttpLayer::default();
        layer.probe = false;

        Self {
            net: HttpNet::Script(script),
            buffers: ReadBuffers::new(READ_BUFFER_SIZE, READ_BUFFER_LIMIT),
            layer,
            context,
        }
    }

    /// A host as [`HttpHost::scripted`] builds it, offering the ALPN
    /// protocols of `tls` as [`HttpHost::new`] does.
    #[cfg(test)]
    pub(crate) fn scripted_tls(script: Script, tls: &Tls, context: C) -> Self {
        let mut layer = layer(tls);
        layer.probe = false;

        Self {
            net: HttpNet::Script(script),
            buffers: ReadBuffers::new(READ_BUFFER_SIZE, READ_BUFFER_LIMIT),
            layer,
            context,
        }
    }

    /// The requests the script of a scripted host received, each as
    /// written; none for a host over the network.
    #[cfg(all(test, any(feature = "gcal", feature = "msgraph")))]
    pub(crate) fn sent(&self) -> crate::http_script::Requests {
        match &self.net {
            HttpNet::Script(script) => script.requests(),
            HttpNet::Host(_) => Default::default(),
        }
    }

    /// Runs a coroutine over [`Http`] to completion, each request
    /// answered by the layer over the network.
    ///
    /// The coroutine comes behind a trait object, so this loop compiles
    /// once per output type, not once per method.
    pub fn pump<O>(&mut self, coroutine: Pin<&mut dyn Future<Output = O>>) -> O {
        let Self {
            net,
            buffers,
            layer,
            ..
        } = self;

        let mut pump = Pump::<Http, _, _>::new(coroutine, ReadBufferNone::default());

        loop {
            match pump.resume() {
                PumpState::Yielded { request, answer } => {
                    let reply = pin!(layer.answer(NET, request));
                    answer.reply(net.pump(buffers, reply));
                }
                PumpState::Complete(output) => break output,
            }
        }
    }
}

impl HttpNet {
    /// Runs a coroutine over the network requests to completion, a read
    /// asking no deadline waiting the host's read timeout.
    fn pump<O>(
        &mut self,
        buffers: &mut ReadBuffers,
        coroutine: Pin<&mut dyn Future<Output = O>>,
    ) -> O {
        let mut pump = Pump::<Net, _, _>::new(coroutine, buffers);

        loop {
            let (request, answer) = match pump.resume() {
                PumpState::Yielded { request, answer } => (request, answer),
                PumpState::Complete(output) => break output,
            };

            match self {
                Self::Host(host) => host.answer(request, answer),
                #[cfg(test)]
                Self::Script(script) => script.answer(request, answer),
            }
        }
    }
}

/// The layer of a host, its `https` connections offering the ALPN
/// protocols of `tls`, none when it names none.
fn layer(tls: &Tls) -> HttpLayer {
    let mut layer = HttpLayer::default();
    layer.alpn = tls.rustls.alpn.clone();
    layer
}

#[cfg(test)]
mod tests {
    use std::pin::pin;

    use io_free::{io::Io, net::NetEndpoint};
    use io_http::{
        coroutine::{
            Http, HttpRedirectDecideParams, HttpRedirectDecision, HttpSendParams,
            http_redirect_decide, http_send,
        },
        rfc9110::{request::HttpRequest, status::HttpStatusCode},
    };
    use pimalaya_stream::tls::Tls;
    use url::Url;

    use crate::{http::HttpHost, http_script::Script};

    /// A 3xx comes back to the coroutine as its response, the host
    /// sending nothing more.
    #[test]
    fn a_redirect_comes_back_unfollowed() {
        let response = "HTTP/1.1 302 Found\r\nLocation: https://other.example/\r\n\
                        Content-Length: 0\r\n\r\n";
        let (script, requests) = Script::new(vec![response.as_bytes().to_vec()]);
        let mut host = HttpHost::scripted(script, ());

        let url = Url::parse("https://example.com/").unwrap();
        let params = HttpSendParams::new(HttpRequest::get(url));
        let output = host.pump(pin!(http_send(Io::<Http>::new(), params)));

        assert_eq!(output.unwrap().status, HttpStatusCode(302));
        assert_eq!(requests.lock().unwrap().len(), 1);
    }

    /// The host decides each redirect as the coroutine proposes, whatever
    /// the origin.
    #[test]
    fn a_redirect_is_decided_as_the_coroutine_proposes() {
        let (script, requests) = Script::new(Vec::new());
        let mut host = HttpHost::scripted(script, ());
        let proposals = [
            HttpRedirectDecision::Stop,
            HttpRedirectDecision::FollowWithoutAuth,
            HttpRedirectDecision::FollowWithAuth,
        ];

        for proposed in proposals {
            for same_origin in [true, false] {
                let params = HttpRedirectDecideParams {
                    status: HttpStatusCode(302),
                    method: String::from("GET"),
                    from: Url::parse("https://example.com/").unwrap(),
                    to: Url::parse("https://other.example/").unwrap(),
                    same_origin,
                    proposed,
                };
                let decide = pin!(http_redirect_decide(Io::<Http>::new(), params));
                assert_eq!(host.pump(decide), proposed);
            }
        }

        assert!(requests.lock().unwrap().is_empty());
    }

    /// A host offers the ALPN protocols its TLS names, and none when it
    /// names none, in place of the layer's own `http/1.1`.
    #[test]
    fn the_host_offers_the_alpn_protocols_of_its_tls() {
        let alpn_of = |alpn: Vec<String>| {
            let ok = b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n".to_vec();
            let (script, _) = Script::new([ok]);
            let endpoints = script.endpoints();
            let mut tls = Tls::default();
            tls.rustls.alpn = alpn;
            let mut host = HttpHost::scripted_tls(script, &tls, ());

            let url = Url::parse("https://example.com/").unwrap();
            let params = HttpSendParams::new(HttpRequest::get(url));
            host.pump(pin!(http_send(Io::<Http>::new(), params)))
                .unwrap();

            let endpoints = endpoints.lock().unwrap();
            match &endpoints[..] {
                [NetEndpoint::Tls { alpn, .. }] => alpn.clone(),
                other => panic!("{other:?}"),
            }
        };

        assert_eq!(alpn_of(vec![String::from("h2")]), ["h2"]);
        assert!(alpn_of(Vec::new()).is_empty());
    }
}
