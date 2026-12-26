//! # Vdir client
//!
//! What a `vdir` command runs on: the App and io-vdir's
//! [`VdirPimSession`] of the account's vdir backend, opened by the session
//! of the run (`crate::session`) and lent for one command. It resolves the
//! collection names to their paths under the home, and refuses what a
//! command would overwrite.

use std::fs;

use anyhow::{Error, Result};
use io_free::run::Run;
use io_pim::error::{PimError, PimErrorCode};
use io_vdir::{
    client::{VdirRun, error::VdirClientError},
    item::locate::VdirItemLocateError,
    path::{VdirPath, is_dir_name},
    pim::{VdirPimDomain, VdirPimSession},
};
use pimalaya_cli::error::CodedError;

use crate::{
    app::App,
    error::{
        code::{ErrorCode, calendar_duplicate},
        item::EVENT_NAMED,
        pim::report,
    },
};

/// The vdir client every command runs against.
pub struct VdirClient<'a> {
    /// The catalogue io-vdir's commands run on.
    pub app: &'a mut App<'static>,
    /// The session they are lent: the home directory.
    pub session: &'a VdirPimSession,
}

impl VdirClient<'_> {
    /// Resolves a collection id to its directory under the home.
    ///
    /// An id the home holds no directory of is refused here, io-vdir
    /// would otherwise surface a raw OS error, or remove whatever an id
    /// that is not one directory name reaches.
    pub fn collection_path(&mut self, id: &str) -> Result<VdirPath> {
        let path = self.collection_dir(id)?;
        path.ok_or_else(|| {
            let message = format!("Collection `{id}` not found");
            CodedError::new(ErrorCode::CalendarNotFound, message).into()
        })
    }

    /// Refuses to create the collection `id` when the home already holds
    /// it, coded `calendar-duplicate`: io-vdir creates its directory over
    /// an existing one and rewrites its metadata files.
    pub fn check_collection_absent(&mut self, id: &str) -> Result<()> {
        match self.collection_dir(id)? {
            Some(_) => Err(calendar_duplicate(id)),
            None => Ok(()),
        }
    }

    /// Refuses to rename the collection `id` to `new_id` when the home
    /// holds `new_id` already, coded `calendar-duplicate`: the rename
    /// would fail on a full directory with the raw OS error, and replace
    /// an empty one. A `new_id` that is not one directory name is left to
    /// io-vdir.
    pub fn check_rename_target_absent(&self, id: &str, new_id: &str) -> Result<()> {
        let target = self.session.root.join(new_id);

        if is_dir_name(new_id) && fs::symlink_metadata(target.as_str()).is_ok() {
            let message = format!("Cannot rename calendar `{id}` to `{new_id}`: it exists already");
            return Err(CodedError::new(ErrorCode::CalendarDuplicate, message).into());
        }

        Ok(())
    }

    /// Refuses to move or copy the item `id` into `target` when `target`
    /// holds an item of that id already, coded `item-duplicate`: io-vdir
    /// replaces the target's file, and its event would be lost.
    pub fn check_item_absent(
        &mut self,
        target: &VdirPath,
        target_name: &str,
        id: &str,
        verb: &str,
    ) -> Result<()> {
        match self.app.vdir_item_locate(target, id) {
            Ok(_) => {
                let message = format!(
                    "Cannot {verb} item `{id}` into `{target_name}`: it holds an item of that id already"
                );
                Err(CodedError::new(ErrorCode::ItemDuplicate, message).into())
            }
            Err(VdirClientError::ItemLocate(VdirItemLocateError::NotFound(_))) => Ok(()),
            Err(err) => Err(error(err)),
        }
    }

    /// The directory of the collection `id`, when `id` is one directory
    /// name naming a directory that exists.
    fn collection_dir(&mut self, id: &str) -> Result<Option<VdirPath>> {
        let session = self.session;
        let dir = self.app.run(|io| session.collection_dir(io, id));
        Ok(dir?)
    }
}

/// The failure of a command, coded as the unified ones': an item io-vdir
/// did not find in its collection is `event-not-found`, and so is an id no
/// item of a collection can have (`a/b`).
pub fn error(err: VdirClientError) -> Error {
    report(VdirPimDomain::Calendar.error(err))
}

/// `err`, a failure of the binding, told what calendula answers it with:
/// an event not found how one is named, a name no directory can have the
/// option giving the calendar another id.
pub fn worded(mut err: PimError) -> PimError {
    let named = err.text.starts_with("Calendar name `");

    match err.code {
        PimErrorCode::EventNotFound => err.text.push_str(EVENT_NAMED),
        PimErrorCode::Backend if named => {
            err.text.push_str(": give the calendar an id with `--id`");
        }
        _ => {}
    }

    err
}

#[cfg(test)]
mod tests {
    use std::fs;

    use pimalaya_cli::error::code_of;
    use tempfile::TempDir;

    use crate::{
        backend::Backend,
        client::Client,
        config::{AccountConfig, Config, VdirConfig},
        error::code::ErrorCode,
        session::LoadedAccount,
        shared::calendar::CalendarDiff,
    };

    /// The unified client over a home holding the calendar `cal` and its
    /// one item `a`.
    fn client() -> (TempDir, Client) {
        let home = tempfile::tempdir().unwrap();
        fs::create_dir(home.path().join("cal")).unwrap();
        fs::write(home.path().join("cal").join("a.ics"), "BEGIN:VCALENDAR\r\n").unwrap();

        let account = AccountConfig {
            vdir: Some(VdirConfig {
                root: home.path().to_path_buf(),
            }),
            ..Default::default()
        };
        let loaded = LoadedAccount::new(Config::default(), String::from("a"), account);
        (home, Client::unified(&loaded, Backend::Vdir).unwrap())
    }

    /// An event not found says so once, then how an event is named,
    /// io-vdir's words its cause.
    #[test]
    fn a_missing_item_or_calendar_carries_its_code() {
        let (_home, mut client) = client();

        let err = client.get_item("cal", "nope").unwrap_err();
        assert_eq!(code_of(&err), Some(ErrorCode::EventNotFound), "{err:#}");
        assert!(!format!("{err:#}").contains("Read item"), "{err:#}");
        assert_eq!(
            err.to_string(),
            "Event `nope` not found in calendar `cal`; an event is named by the id `event list` \
             shows, `event read --uid <UID>` reading it by its iCalendar UID"
        );

        let err = client.delete_item("cal", "nope", None, None).unwrap_err();
        assert_eq!(code_of(&err), Some(ErrorCode::EventNotFound), "{err:#}");

        let patch = CalendarDiff {
            name: Some("Renamed".into()),
            ..Default::default()
        };
        let err = client.update_calendar("nope", patch).unwrap_err();
        assert_eq!(code_of(&err), Some(ErrorCode::CalendarNotFound), "{err:#}");
    }

    /// A name no directory can have is answered with the option giving the
    /// calendar another id; a refused id is not.
    #[test]
    fn a_name_no_directory_can_have_is_told_of_the_id() {
        let (_home, mut client) = client();

        let err = client.create_calendar(None, "a/b", None, None).unwrap_err();
        assert_eq!(
            err.to_string(),
            "Calendar name `a/b` is not one directory name: give the calendar an id with `--id`"
        );

        let created = client.create_calendar(Some(".."), "a", None, None);
        let expected = "Calendar id `..` is not one directory name";
        assert_eq!(created.unwrap_err().to_string(), expected);
    }

    /// An update naming no item of the calendar fails `event-not-found` and
    /// writes nothing; one naming an item overwrites it.
    #[test]
    fn an_update_of_a_missing_item_creates_nothing() {
        let (home, mut client) = client();
        let ical = b"BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n";

        let updated = client.update_item("cal", "nope", ical, None, None, None);
        let err = updated.unwrap_err();
        assert_eq!(code_of(&err), Some(ErrorCode::EventNotFound), "{err:#}");
        assert!(!home.path().join("cal").join("nope.ics").exists());

        client
            .update_item("cal", "a", ical, None, None, None)
            .unwrap();
        let stored = fs::read(home.path().join("cal").join("a.ics")).unwrap();
        assert_eq!(stored, ical);
    }

    /// An item file located but not read fails its read as unreadable.
    #[cfg(unix)]
    #[test]
    fn an_unreadable_item_file_is_coded_unreadable() {
        use std::os::unix::fs::PermissionsExt;

        let (home, mut client) = client();
        let path = home.path().join("cal").join("a.ics");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();

        if fs::read(&path).is_ok() {
            return;
        }

        let err = client.get_item("cal", "a").unwrap_err();
        assert_eq!(code_of(&err), Some(ErrorCode::EventUnreadable), "{err:#}");
    }
}
