// SPDX-License-Identifier: GPL-3.0-or-later
//! Compatibility with GnuPG (skipped if `gpg` is not available).

use rustlook_crypto::Verification;
use rustlook_crypto::pgp;
use std::io::Write;
use std::process::{Command, Stdio};

/// `--homedir` and not `GNUPGHOME`, which portable Windows builds of GnuPG ignore.
fn command(home: &std::path::Path) -> Command {
    let mut c = Command::new("gpg");
    c.arg("--homedir").arg(home);
    c
}

fn gpg(home: &std::path::Path, args: &[&str], input: &[u8]) -> (bool, Vec<u8>) {
    let mut c = command(home)
        .args(["--batch", "--yes", "--pinentry-mode", "loopback", "--passphrase", ""])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin.take().unwrap().write_all(input).unwrap();
    let o = c.wait_with_output().unwrap();
    // Shown by the test runner only when the test fails.
    println!("gpg {args:?}: {}\n{}", o.status, String::from_utf8_lossy(&o.stderr));
    (o.status.success(), o.stdout)
}

#[test]
fn interoperates_with_gnupg() {
    if Command::new("gpg").arg("--version").output().is_err() {
        eprintln!("gpg not available: test skipped");
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let dir = home.path();
    let ours = pgp::generate("Ana", "ana@example.org").unwrap();
    let ours_pub = pgp::public_of(&ours).unwrap();
    assert!(gpg(dir, &["--import"], ours_pub.as_bytes()).0);
    // gpg creates its key (that of "Luis") with an encryption subkey.
    assert!(
        gpg(
            dir,
            &["--quick-gen-key", "Luis <luis@example.org>", "ed25519", "default", "never"],
            b""
        )
        .0
    );
    let fpr = {
        let o = command(dir)
            .args(["--batch", "--with-colons", "--list-keys", "luis@example.org"])
            .output()
            .unwrap();
        let s = String::from_utf8(o.stdout).unwrap();
        s.lines().find(|l| l.starts_with("fpr:")).unwrap().split(':').nth(9).unwrap().to_string()
    };
    assert!(gpg(dir, &["--quick-add-key", &fpr, "cv25519", "encr", "never"], b"").0);
    let (_, luis_pub) = gpg(dir, &["--armor", "--export", "luis@example.org"], b"");
    let luis_pub = String::from_utf8(luis_pub).unwrap();
    assert!(pgp::key_info(&luis_pub).is_ok());

    // gpg accepts our signature.
    let data = b"Hola desde Rustlook\r\n";
    let sig = pgp::sign_detached(&ours, "", data).unwrap();
    std::fs::write(dir.join("d"), data).unwrap();
    std::fs::write(dir.join("d.asc"), &sig).unwrap();
    let ok = command(dir)
        .args(["--batch", "--verify"])
        .arg(dir.join("d.asc"))
        .arg(dir.join("d"))
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(ok.success());

    // gpg decrypts what we encrypt for Luis.
    let enc = pgp::encrypt(std::slice::from_ref(&luis_pub), Some((&ours, "")), b"secreto").unwrap();
    let (ok, out) = gpg(dir, &["--decrypt"], enc.as_bytes());
    assert!(ok);
    assert_eq!(out, b"secreto");

    // We can read what gpg signs and encrypts for us.
    let (ok, enc) = gpg(
        dir,
        &[
            "--armor",
            "--sign",
            "--encrypt",
            "-u",
            "luis@example.org",
            "-r",
            "ana@example.org",
            "--trust-model",
            "always",
        ],
        b"de gpg",
    );
    assert!(ok);
    let d = pgp::decrypt(
        &ours,
        "",
        std::slice::from_ref(&luis_pub),
        std::str::from_utf8(&enc).unwrap(),
    )
    .unwrap();
    assert_eq!(d.data, b"de gpg");
    assert!(matches!(d.signature, Some(Verification::Good { .. })), "{:?}", d.signature);
    // And its detached signature.
    let (_, gsig) = gpg(dir, &["--armor", "--detach-sign", "-u", "luis@example.org"], data);
    let v = pgp::verify_detached(&[luis_pub], data, std::str::from_utf8(&gsig).unwrap());
    assert!(matches!(v, Verification::Good { .. }), "{v:?}");
}
