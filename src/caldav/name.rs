//! # CalDAV resource names
//!
//! The name `event add` proposes for a new resource, read off the
//! iCalendar written.

use ical::{
    component::{vevent::VEVENT, vjournal::VJOURNAL, vtodo::VTODO},
    prop::uid::UID,
    tree::cst::IcalCst,
};
use io_webdav::rfc4918::encode_id;

/// Derives the resource name a create PUTs to from the item's `UID`.
///
/// The `UID` is minted through [`encode_id`], so `@` goes as `%40`: the
/// spelling servers answer in listings, and the id the create returns is
/// the one a listing gives. A content digest stands in when the bytes
/// carry none. Only a proposal: a server naming the resource itself
/// reports its choice in `Location`, which io-webdav returns instead.
pub fn new_resource_name(contents: &[u8]) -> String {
    let uid = IcalCst::parse(contents).ok().and_then(|cst| {
        let components = cst.components::<VEVENT>();
        let mut components = components
            .chain(cst.components::<VTODO>())
            .chain(cst.components::<VJOURNAL>());

        components
            .find_map(|component| component.prop::<UID>())
            .map(|uid| uid.0.into_owned())
    });

    match uid {
        Some(uid) if is_safe_segment(&uid) => encode_id(&uid),
        _ => format!("{:016x}", fnv1a(contents)),
    }
}

/// Whether a `UID` can name a resource: no empty value, no separator, no
/// character but `@` needing percent-encoding.
fn is_safe_segment(uid: &str) -> bool {
    !uid.is_empty()
        && uid.len() <= 128
        && uid
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@'))
}

/// A 64-bit FNV-1a digest, the fallback name for a `UID`-less body.
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;

    for &byte in bytes {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }

    hash
}

#[cfg(test)]
mod tests {
    use crate::caldav::name::*;

    #[test]
    fn a_resource_name_comes_from_the_uid_when_it_is_url_safe() {
        let calendar = concat!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//x//y//EN\r\n",
            "BEGIN:VEVENT\r\nUID:event-1@example.org\r\nDTSTAMP:20260101T000000Z\r\n",
            "DTSTART:20260814T090000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
        );

        assert_eq!(
            new_resource_name(calendar.as_bytes()),
            "event-1%40example.org"
        );
    }

    /// A to-do and a journal entry are named after their UID as an event
    /// is, never by a digest.
    #[test]
    fn a_todo_or_a_journal_is_named_after_its_uid() {
        for kind in ["VTODO", "VJOURNAL"] {
            let calendar = format!(
                "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//x//y//EN\r\nBEGIN:{kind}\r\n\
                 UID:todo-1\r\nDTSTAMP:20260101T000000Z\r\nEND:{kind}\r\nEND:VCALENDAR\r\n"
            );

            assert_eq!(new_resource_name(calendar.as_bytes()), "todo-1", "{kind}");
        }
    }

    #[test]
    fn an_unsafe_or_missing_uid_falls_back_to_a_digest() {
        let slashed = concat!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//x//y//EN\r\n",
            "BEGIN:VEVENT\r\nUID:a/b\r\nDTSTAMP:20260101T000000Z\r\n",
            "DTSTART:20260814T090000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
        );

        let name = new_resource_name(slashed.as_bytes());
        assert_eq!(name.len(), 16);
        assert!(name.chars().all(|c| c.is_ascii_hexdigit()));

        assert_eq!(name, new_resource_name(slashed.as_bytes()));
        assert_ne!(name, new_resource_name(b"other bytes entirely"));
    }
}
