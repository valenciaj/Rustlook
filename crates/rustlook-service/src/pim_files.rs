// SPDX-License-Identifier: GPL-3.0-or-later
//! Import and export contacts (`.vcf`) and calendars (`.ics`).
//!
//! What is imported behaves as if it had been typed in: in a calendar or address book that syncs,
//! it is uploaded to the server.

use crate::calendar::local_tz;
use crate::{Result, Service};
use rustlook_core::{NewContact, NewEvent, NewTask};
pub use rustlook_dav::ical::CalendarFile;
pub use rustlook_dav::vcard::CardFile;
use rustlook_dav::{decode, ical, vcard};
use rustlook_i18n::tr;
use rustlook_store::{BulkAdded, TaskFilter};
use serde::Serialize;

/// Result of importing contacts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ContactsImport {
    pub imported: usize,
    /// Skipped because the address book already had them.
    pub duplicates: usize,
    /// Without a name or email, or groups of contacts.
    pub failed: usize,
}

/// Result of importing a calendar.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct CalendarImport {
    pub events: usize,
    pub tasks: usize,
    /// Skipped because the calendar already had them.
    pub duplicates: usize,
    /// Unreadable, or rejected by the calendar (tasks where it only takes events).
    pub failed: usize,
    /// Days of recurring events that were changed or cancelled on their own; they are left as
    /// the rest of the series.
    pub exceptions: usize,
}

fn invalid(m: &str) -> crate::Error {
    rustlook_core::Error::Invalid(m.into()).into()
}

/// Reads a contacts file.
pub fn read_contacts(data: &[u8]) -> Result<CardFile> {
    vcard::parse_file(&decode(data)).ok_or_else(|| invalid(tr("there are no contacts in the file")))
}

/// Reads a calendar file.
pub fn read_calendar(data: &[u8]) -> Result<CalendarFile> {
    ical::parse_file(&decode(data))
        .filter(|f| !f.events.is_empty() || !f.todos.is_empty() || f.unreadable > 0)
        .ok_or_else(|| invalid(tr("there are no events or tasks in the file")))
}

/// Trimmed as the database does, so that repeated ones are recognised.
fn trimmed(list: Vec<String>) -> Vec<String> {
    list.iter()
        .flat_map(|s| s.lines())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn title(s: &str) -> String {
    let s = s.trim();
    if s.is_empty() { tr("(untitled)").to_string() } else { s.to_string() }
}

/// With its picture. One that is only a link is left out: it is not looked up on the internet.
fn contact(c: vcard::Card) -> (NewContact, Option<Vec<u8>>) {
    let photo = match c.photo {
        Some(vcard::Photo::Data(data)) => Some(data),
        Some(vcard::Photo::Link(_)) | None => None,
    };
    let organization = c.organization.trim().to_string();
    let name = c.full_name.trim();
    let contact = NewContact {
        address_book_id: 0,
        uid: c.uid,
        // The card of a company may only have its name there.
        full_name: if name.is_empty() { organization.clone() } else { name.to_string() },
        // One wrong address must not leave out the whole contact.
        emails: trimmed(c.emails).into_iter().filter(|e| e.contains('@')).collect(),
        phones: trimmed(c.phones),
        organization,
        notes: c.notes,
        categories: c.categories.unwrap_or_default(),
        // Nor a field without a name.
        custom: c
            .custom
            .unwrap_or_default()
            .into_iter()
            .filter(|f| !f.label.trim().is_empty())
            .collect(),
    };
    (contact, photo)
}

fn event(e: ical::IcalEvent) -> NewEvent {
    NewEvent {
        calendar_id: 0,
        uid: e.uid,
        summary: title(&e.summary),
        description: e.description,
        location: e.location.trim().to_string(),
        start: e.start,
        end: e.end,
        all_day: e.all_day,
        rrule: e.rrule,
        reminder: e.reminder,
    }
}

fn task(t: ical::IcalTodo) -> NewTask {
    NewTask {
        calendar_id: 0,
        uid: t.uid,
        summary: title(&t.summary),
        description: t.description,
        due: t.due,
        all_day: t.all_day,
        priority: t.priority,
        status: t.status,
        percent: t.percent,
        completed: t.completed,
        parent_uid: t.parent_uid,
        depends_on: t.depends_on,
        labels: t.labels,
    }
    .normalized(chrono::Utc::now())
}

impl Service {
    /// Adds the contacts of a file to an address book.
    pub fn import_contacts(&self, address_book_id: i64, file: CardFile) -> Result<ContactsImport> {
        let contacts: Vec<_> = file.cards.into_iter().map(contact).collect();
        let r = self.store().import_contacts(address_book_id, &contacts)?;
        Ok(ContactsImport {
            imported: r.added,
            duplicates: r.existing,
            failed: r.failed + file.groups,
        })
    }

    /// Adds the events and tasks of a file to a calendar.
    pub fn import_calendar(&self, calendar_id: i64, file: CalendarFile) -> Result<CalendarImport> {
        let events: Vec<NewEvent> = file.events.into_iter().map(event).collect();
        let tasks: Vec<NewTask> = file.todos.into_iter().map(task).collect();
        let (e, t): (BulkAdded, BulkAdded) =
            self.store().import_calendar(calendar_id, &events, &tasks)?;
        Ok(CalendarImport {
            events: e.added,
            tasks: t.added,
            duplicates: e.existing + t.existing,
            failed: e.failed + t.failed + file.unreadable,
            exceptions: file.exceptions,
        })
    }

    /// Contacts of an address book, or of all of them, as vCard.
    pub fn export_contacts(&self, address_book_id: Option<i64>) -> Result<String> {
        let store = self.store();
        if let Some(id) = address_book_id
            && !store.address_books()?.iter().any(|b| b.id == id)
        {
            return Err(rustlook_store::Error::NotFound.into());
        }
        let mut cards = Vec::new();
        for c in store.contacts(address_book_id)? {
            let photo = store.contact_photo(c.id)?.map(vcard::Photo::Data);
            cards.push(vcard::Card { photo, ..c.contact.into() });
        }
        Ok(vcard::write_file(&cards))
    }

    /// Events and tasks of a calendar, or of all of them, as iCalendar.
    pub fn export_calendar(&self, calendar_id: Option<i64>) -> Result<String> {
        let store = self.store();
        let name = match calendar_id {
            Some(id) => store.calendar(id)?.calendar.name,
            None => String::new(),
        };
        let events: Vec<ical::IcalEvent> =
            store.events(calendar_id)?.into_iter().map(|e| e.event.into()).collect();
        let tasks: Vec<ical::IcalTodo> = store
            .tasks(TaskFilter { calendar_id, include_closed: true })?
            .into_iter()
            .map(|t| t.task.into())
            .collect();
        Ok(ical::write_file(&name, &events, &tasks, &local_tz()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustlook_core::{NewCalendar, TaskStatus};

    fn service() -> Service {
        Service::in_memory(std::sync::Arc::new(rustlook_secrets::MemorySecrets::default())).unwrap()
    }

    /// REV says when the file was written, to the second.
    fn without_dates(vcf: &str) -> Vec<&str> {
        vcf.lines().filter(|l| !l.starts_with("REV:")).collect()
    }

    #[test]
    fn contacts_there_and_back() {
        let svc = service();
        let book = svc.store().address_books().unwrap()[0].id;
        let vcf = b"BEGIN:VCARD\nFN: Ana \nEMAIL:ana@x.es\nEMAIL:no vale\nTEL: 600 \nEND:VCARD\n\
            BEGIN:VCARD\nUID:u1\nORG:ACME;Ventas\nEND:VCARD\n\
            BEGIN:VCARD\nUID:u1\nFN:Repetida\nEND:VCARD\n\
            BEGIN:VCARD\nNOTE:nadie\nEND:VCARD\n\
            BEGIN:VCARD\nFN:Grupo\nKIND:group\nEND:VCARD\n";
        let import = |svc: &Service, book, data: &[u8]| {
            let r = svc.import_contacts(book, read_contacts(data).unwrap()).unwrap();
            (r.imported, r.duplicates, r.failed)
        };
        assert_eq!(import(&svc, book, vcf), (2, 1, 2));
        // Again: nothing new, not even the one without a UID.
        assert_eq!(import(&svc, book, vcf), (0, 3, 2));
        let all = svc.store().contacts(None).unwrap();
        let names: Vec<_> = all.iter().map(|c| c.contact.full_name.as_str()).collect();
        assert_eq!(names, ["ACME", "Ana"]);
        assert_eq!(all[1].contact.emails, ["ana@x.es"]);

        let vcf = svc.export_contacts(Some(book)).unwrap();
        assert_eq!(import(&svc, book, vcf.as_bytes()), (0, 2, 0));
        let other = service();
        assert_eq!(import(&other, book, vcf.as_bytes()), (2, 0, 0));
        assert_eq!(without_dates(&other.export_contacts(None).unwrap()), without_dates(&vcf));

        assert!(read_contacts(b"hola").is_err());
        let file = || read_contacts(vcf.as_bytes()).unwrap();
        assert!(svc.import_contacts(99, file()).is_err());
        assert!(svc.export_contacts(Some(99)).is_err());
    }

    #[test]
    fn everything_in_a_contact_there_and_back() {
        const GIF: &[u8] = b"GIF89a\x01\0\x01\0\0\0\0;";
        let svc = service();
        let book = svc.store().address_books().unwrap()[0].id;
        let vcf = b"BEGIN:VCARD\nFN:Ana\nCATEGORIES:Amigos, amigos,Trabajo\n\
            X-RUSTLOOK-FIELD:Talla\\nM\nX-RUSTLOOK-FIELD:\\nsin nombre\n\
            PHOTO;GIF;ENCODING=BASE64:R0lGODlhAQABAAAAADs=\nEND:VCARD\n\
            BEGIN:VCARD\nFN:Luis\nPHOTO;VALUE=uri:https://x.es/luis.png\nEND:VCARD\n";
        let import = |svc: &Service, data: &[u8]| {
            let r = svc.import_contacts(book, read_contacts(data).unwrap()).unwrap();
            (r.imported, r.duplicates, r.failed)
        };
        assert_eq!(import(&svc, vcf), (2, 0, 0));
        assert_eq!(import(&svc, vcf), (0, 2, 0));

        let exported = svc.export_contacts(None).unwrap();
        let other = service();
        assert_eq!(import(&other, exported.as_bytes()), (2, 0, 0));
        assert_eq!(without_dates(&other.export_contacts(None).unwrap()), without_dates(&exported));
        let store = other.store();
        let all = store.contacts(None).unwrap();
        assert_eq!(all[0].contact.categories, ["Amigos", "Trabajo"]);
        assert_eq!(all[0].contact.custom.len(), 1);
        assert_eq!(store.contact_photo(all[0].id).unwrap().as_deref(), Some(GIF));
        assert_eq!(store.contact_photo(all[1].id).unwrap(), None);
    }

    #[test]
    fn calendar_there_and_back() {
        let svc = service();
        let cal = svc.store().calendars().unwrap()[0].id;
        let ics = b"BEGIN:VCALENDAR\n\
            BEGIN:VEVENT\nUID:a\nDTSTART:20260706T160000Z\nRRULE:FREQ=WEEKLY\n\
            EXDATE:20260713T160000Z\nEND:VEVENT\n\
            BEGIN:VEVENT\nDTSTART;VALUE=DATE:20261224\nSUMMARY:Nochebuena\nEND:VEVENT\n\
            BEGIN:VEVENT\nUID:mal\nSUMMARY:x\nDTSTART:20260706T160000Z\nRRULE:lunes\nEND:VEVENT\n\
            BEGIN:VTODO\nUID:t\nSUMMARY:Hecha\nSTATUS:COMPLETED\n\
            COMPLETED:20260701T100000Z\nEND:VTODO\nEND:VCALENDAR\n";
        let import = |svc: &Service, cal, data: &[u8]| {
            svc.import_calendar(cal, read_calendar(data).unwrap()).unwrap()
        };
        let r = import(&svc, cal, ics);
        assert_eq!((r.events, r.tasks, r.duplicates, r.failed, r.exceptions), (2, 1, 0, 1, 1));
        let r = import(&svc, cal, ics);
        assert_eq!((r.events, r.tasks, r.duplicates, r.failed), (0, 0, 3, 1));
        assert_eq!(svc.store().events(None).unwrap()[0].event.summary, "(untitled)");

        // Another calendar does take them, and what is exported gives the same again.
        let new = NewCalendar { name: "Copia".into(), ..Default::default() };
        let copy = svc.store().add_calendar(&new).unwrap().id;
        let exported = svc.export_calendar(Some(cal)).unwrap();
        let r = import(&svc, copy, exported.as_bytes());
        assert_eq!((r.events, r.tasks, r.duplicates, r.failed, r.exceptions), (2, 1, 0, 0, 0));
        let events = |id| -> Vec<_> {
            let v = svc.store().events(Some(id)).unwrap();
            v.into_iter().map(|e| NewEvent { calendar_id: 0, ..e.event }).collect()
        };
        assert_eq!(events(cal), events(copy));
        let filter = TaskFilter { calendar_id: Some(copy), include_closed: true };
        assert_eq!(svc.store().tasks(filter).unwrap()[0].task.status, TaskStatus::Completed);
        assert_eq!(svc.export_calendar(None).unwrap().matches("BEGIN:VEVENT").count(), 4);

        // A calendar without tasks.
        let new = NewCalendar { name: "Solo eventos".into(), ..Default::default() };
        let only = svc.store().add_calendar(&new).unwrap().id;
        svc.store().set_calendar_components(only, true, false).unwrap();
        let r = import(&svc, only, ics);
        assert_eq!((r.events, r.tasks, r.failed), (2, 0, 2));

        assert!(read_calendar(b"BEGIN:VCALENDAR\nEND:VCALENDAR").is_err());
        assert!(svc.export_calendar(Some(99)).is_err());
    }

    /// The subtask comes before its main task in the file.
    #[test]
    fn task_relations_there_and_back() {
        let svc = service();
        let ics = b"BEGIN:VCALENDAR\n\
            BEGIN:VTODO\nUID:hija\nSUMMARY:Pintar\nRELATED-TO:madre\n\
            RELATED-TO;RELTYPE=DEPENDS-ON:otra\nCATEGORIES:Casa\nPERCENT-COMPLETE:40\nEND:VTODO\n\
            BEGIN:VTODO\nUID:madre\nSUMMARY:Obra\nEND:VTODO\n\
            BEGIN:VTODO\nUID:otra\nSUMMARY:Comprar\nEND:VTODO\nEND:VCALENDAR\n";
        let check = |svc: &Service, data: &[u8]| {
            let cal = svc.store().calendars().unwrap()[0].id;
            let r = svc.import_calendar(cal, read_calendar(data).unwrap()).unwrap();
            assert_eq!((r.tasks, r.failed), (3, 0));
            let tasks = svc.store().tasks(TaskFilter::default()).unwrap();
            let t = &tasks.iter().find(|t| t.task.uid == "hija").unwrap().task;
            assert_eq!(t.parent_uid.as_deref(), Some("madre"));
            assert_eq!(
                (&t.depends_on[..], &t.labels[..]),
                (&["otra".into()][..], &["Casa".into()][..])
            );
            assert_eq!(t.percent, 40);
        };
        check(&svc, ics);
        check(&service(), svc.export_calendar(None).unwrap().as_bytes());
    }
}
