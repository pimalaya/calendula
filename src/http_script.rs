//! # HTTP script
//!
//! A network answering each request with the next scripted response, for
//! the tests running the CalDAV, JMAP, Google and Graph backends through
//! calendula's net module and io-http's real layer, without a network.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use io_free::{
    buffer::HostBuffers,
    net::{
        Handle, NetClose, NetError, NetIo, NetWrite, NetYield,
        connect::{NetConnect, NetEndpoint},
        tls::NetTlsUpgrade,
    },
    pump::Answer,
    vocab::Yields,
};

/// The requests a [`Script`] received, each as written.
pub type Requests = Arc<Mutex<Vec<Vec<u8>>>>;

/// The endpoints a [`Script`] was asked to connect to.
pub type Endpoints = Arc<Mutex<Vec<NetEndpoint>>>;

/// A network answering each request with the next scripted response,
/// keeping the requests written to it and the endpoints connected to.
pub struct Script {
    responses: VecDeque<Vec<u8>>,
    response: VecDeque<u8>,
    requests: Requests,
    answered: bool,
    endpoints: Endpoints,
    /// Whether a second connection is refused, the first one only being
    /// served.
    pub once: bool,
}

impl Script {
    /// A network answering `responses` in order, and the requests it
    /// receives.
    pub fn new(responses: impl IntoIterator<Item = Vec<u8>>) -> (Self, Requests) {
        let requests = Requests::default();
        let script = Self {
            responses: responses.into_iter().collect(),
            response: VecDeque::new(),
            requests: requests.clone(),
            answered: true,
            endpoints: Endpoints::default(),
            once: false,
        };

        (script, requests)
    }

    /// The requests written to the script, each as written.
    #[cfg(any(feature = "gcal", feature = "msgraph"))]
    pub fn requests(&self) -> Requests {
        self.requests.clone()
    }

    /// The endpoints the script was asked to connect to, in order, a
    /// refused one included.
    #[cfg(any(feature = "caldav", feature = "msgraph"))]
    pub fn endpoints(&self) -> Endpoints {
        self.endpoints.clone()
    }

    /// Answers one network request: a connection opens, a write is kept.
    ///
    /// A read takes what is left of the response to the last request, the
    /// end of the stream once none is.
    pub fn answer<V, B>(&mut self, ask: NetYield, mut answer: Answer<'_, V, B>)
    where
        V: NetIo,
        B: HostBuffers,
    {
        match ask {
            NetYield::Connect(to) => {
                let mut endpoints = self.endpoints.lock().unwrap();
                let connects = endpoints.len() as u32;
                endpoints.push(to.endpoint);

                if self.once && connects > 0 {
                    let err = std::io::Error::other("Connected twice");
                    answer.fail::<NetConnect>(NetError::failed(err));
                } else {
                    answer.reply(<V as Yields<NetConnect>>::reply(Ok(Handle(connects))));
                }
            }
            NetYield::TlsUpgrade(_) => {
                answer.reply(<V as Yields<NetTlsUpgrade>>::reply(Ok(())));
            }
            NetYield::Write(params) => {
                let mut requests = self.requests.lock().unwrap();

                if self.answered {
                    requests.push(Vec::new());
                    self.answered = false;
                }

                requests
                    .last_mut()
                    .unwrap()
                    .extend_from_slice(&params.bytes);
                answer.reply(<V as Yields<NetWrite>>::reply(Ok(())));
            }
            NetYield::Close(handle) => {
                answer.buffers().remove(handle);
                answer.reply(<V as Yields<NetClose>>::reply(Ok(())));
            }
            NetYield::Read(params) => {
                let handle = params.handle;

                if !self.answered {
                    let response = self.responses.pop_front().unwrap_or_default();
                    self.response = response.into();
                    self.answered = true;
                }

                loop {
                    let spare = answer.spare(handle).expect("read buffer full");
                    let n = spare.len().min(self.response.len());

                    for (byte, read) in spare.iter_mut().zip(self.response.drain(..n)) {
                        *byte = read;
                    }

                    if self.response.is_empty() {
                        answer.filled(handle, n);
                        break;
                    }

                    answer.buffers().filled(handle, n);
                }
            }
            _ => panic!("Unscripted network request"),
        }
    }
}

/// An HTTP/1.1 response of `status` carrying `body` as `content_type`.
pub fn response(status: u16, content_type: &str, body: &str) -> Vec<u8> {
    let len = body.len();

    format!(
        "HTTP/1.1 {status} Scripted\r\nContent-Type: {content_type}\r\n\
         Content-Length: {len}\r\n\r\n{body}"
    )
    .into_bytes()
}
