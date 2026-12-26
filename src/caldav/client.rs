//! # CalDAV client
//!
//! What a `caldav` command runs on: the App and io-webdav's
//! [`WebdavSession`] of the account's CalDAV backend, opened by the
//! session of the run (`crate::session`) and lent for one command.

use io_free::run::Run;
use io_webdav::{
    client::{WebdavSession, error::WebdavClientError},
    rfc4918::{RESOURCETYPE, WebdavMultistatus, propfind::webdav_propfind},
};

use crate::app::App;

/// The CalDAV client every command runs against.
pub struct CaldavClient<'a> {
    /// The catalogue io-webdav's commands run on.
    pub app: &'a mut App<'static>,
    /// The session they are lent: the base URL, the credential, the
    /// discovery caches and the connections.
    pub session: &'a mut WebdavSession,
}

impl CaldavClient<'_> {
    /// Sends one `PROPFIND` of depth 0 to the calendar home set, which a
    /// refused credential answers 401 or 403.
    ///
    /// The `home` route sends nothing when opened, where the `server` route
    /// authenticates its discovery walk, so `account check` proves the
    /// credential of a `home` block with this request. The error is
    /// io-webdav's, as the walk's: the same message and the same code.
    pub fn propfind_home(&mut self) -> Result<(), WebdavClientError> {
        let session = &mut *self.session;
        let home = session.calendar_home_set.clone();
        let home = home.ok_or(WebdavClientError::MissingCalendarHomeSet)?;

        let props = [RESOURCETYPE];
        let multistatus = self.app.run(|io| {
            session.run(io, async |http, base, auth, ua| {
                let path = home.path();
                webdav_propfind::<WebdavMultistatus, _>(http, base, auth, ua, path, 0, &props).await
            })
        });

        multistatus.map(drop).map_err(Into::into)
    }
}
