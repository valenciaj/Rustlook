// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;

fn mailbox(id: &str, name: &str, parent: Option<&str>, role: Option<&str>) -> Value {
    json!({ "id": id, "name": name, "parentId": parent, "role": role,
        "totalEmails": 3, "unreadEmails": 1, "myRights": { "mayReadItems": true } })
}

#[test]
fn folders_and_paths() {
    let all = read_mailboxes(&json!([
        mailbox("a", "Bandeja", None, Some("inbox")),
        mailbox("b", "Año/2026", Some("a"), None),
        mailbox("c", "Enviados", None, None),
        mailbox("d", "Trash", None, None),
        mailbox("e", "Basura", None, Some("trash")),
        mailbox("f", "Todo", None, Some("all")),
        // A loop, which no server should send.
        mailbox("g", "x", Some("h"), None),
        mailbox("h", "y", Some("g"), None),
    ]));
    let find = |id: &str| &all.iter().find(|m| m.id == id).unwrap().folder;
    assert_eq!((find("a").path.as_str(), find("a").name.as_str()), ("INBOX", "Bandeja"));
    assert_eq!(
        utf7_imap::decode_utf7_imap(find("b").path.clone()),
        "INBOX/Año\u{2215}2026",
        "the separator is not taken for another level"
    );
    assert_eq!(find("c").role, Some(FolderRole::Sent), "by name");
    assert_eq!(find("d").role, None, "the server says which one is the Trash");
    assert_eq!(find("e").role, Some(FolderRole::Trash));
    assert_eq!(find("f").role, None);
    assert_ne!(find("g").path, find("h").path);
}

#[test]
fn flags_and_labels() {
    let k: Vec<String> = ["$seen", "$Draft", "$label1", "a b"].map(String::from).to_vec();
    assert_eq!(flags_of(&k), Flags { seen: true, draft: true, ..Flags::default() });
    assert_eq!(labels_of(&k), ["$label1"]);
    assert_eq!(keyword_path("a/b~c"), "keywords/a~1b~0c");
}
