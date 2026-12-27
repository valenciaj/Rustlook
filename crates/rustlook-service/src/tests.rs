// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use rustlook_core::{Security, ServerConfig};
use rustlook_secrets::{BoxFuture, MemorySecrets};

pub(crate) fn new_account() -> NewAccount {
    let s = ServerConfig {
        host: "mail.example.com".into(),
        port: 993,
        security: Security::Tls,
        username: "ana".into(),
    };
    NewAccount {
        auth: Default::default(),
        display_name: "Ana".into(),
        email: "ana@example.com".into(),
        imap: s.clone(),
        smtp: s,
        jmap: None,
    }
}

#[tokio::test]
async fn open_creates_key_and_reopens() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("datos");
    let secrets: Arc<dyn SecretStore> = Arc::new(MemorySecrets::default());
    {
        let svc = Service::open(&data, secrets.clone()).await.unwrap();
        svc.add_account(&new_account(), "pw").await.unwrap();
    }
    let key = secrets.get(&SecretKind::DatabaseKey).await.unwrap().unwrap();
    assert_eq!(key.len(), 64);
    let svc = Service::open(&data, secrets).await.unwrap();
    assert_eq!(svc.store().accounts().unwrap().len(), 1);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&data).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }
}

#[tokio::test]
async fn open_refuses_when_key_lost() {
    let dir = tempfile::tempdir().unwrap();
    Service::open(dir.path(), Arc::new(MemorySecrets::default())).await.unwrap();
    let err = Service::open(dir.path(), Arc::new(MemorySecrets::default())).await.err().unwrap();
    assert!(matches!(err, Error::MissingDatabaseKey(_)));
}

#[tokio::test]
async fn account_password_lifecycle() {
    let svc = Service::in_memory(Arc::new(MemorySecrets::default())).unwrap();
    let a = svc.add_account(&new_account(), "s3cr3t").await.unwrap();
    assert_eq!(svc.account_password(a.id).await.unwrap(), "s3cr3t");
    svc.remove_account(a.id).await.unwrap();
    assert!(svc.store().accounts().unwrap().is_empty());
    assert!(matches!(svc.account_password(a.id).await, Err(Error::MissingPassword(_))));
}

#[tokio::test]
async fn invalid_account_is_rejected() {
    let svc = Service::in_memory(Arc::new(MemorySecrets::default())).unwrap();
    let bad = NewAccount { email: "x".into(), ..new_account() };
    assert!(matches!(svc.add_account(&bad, "pw").await, Err(Error::Invalid(_))));
}

/// Keyring that always fails to store.
struct BrokenSecrets;
impl SecretStore for BrokenSecrets {
    fn get<'a>(
        &'a self,
        _: &'a SecretKind,
    ) -> BoxFuture<'a, rustlook_secrets::Result<Option<String>>> {
        Box::pin(async { Ok(None) })
    }
    fn set<'a>(
        &'a self,
        _: &'a SecretKind,
        _: &'a str,
        _: &'a str,
    ) -> BoxFuture<'a, rustlook_secrets::Result<()>> {
        Box::pin(async { Err(rustlook_secrets::Error::NotUtf8) })
    }
    fn delete<'a>(&'a self, _: &'a SecretKind) -> BoxFuture<'a, rustlook_secrets::Result<()>> {
        Box::pin(async { Ok(()) })
    }
}

#[tokio::test]
async fn keyring_failure_rolls_back_account() {
    let svc = Service::in_memory(Arc::new(BrokenSecrets)).unwrap();
    assert!(svc.add_account(&new_account(), "pw").await.is_err());
    assert!(svc.store().accounts().unwrap().is_empty());
}

#[tokio::test]
async fn oauth_accounts_keep_their_auth() {
    use rustlook_core::{AuthMethod, OAuthProvider};
    let secrets = Arc::new(MemorySecrets::default());
    let svc = Service::in_memory(secrets.clone()).unwrap();
    let google = AuthMethod::OAuth { provider: OAuthProvider::Google };
    let new = NewAccount { auth: google, ..new_account() };
    // An OAuth account cannot be added by password.
    assert!(matches!(svc.add_account(&new, "pw").await, Err(Error::Invalid(_))));

    let tokens = rustlook_oauth::Tokens {
        access_token: "a".into(),
        refresh_token: Some("r".into()),
        expires_at: chrono::Utc::now() + chrono::Duration::hours(1),
    };
    let a = svc.add_oauth_account(&new, &tokens).await.unwrap();
    assert_eq!(
        svc.account_credential(&a).await.unwrap(),
        rustlook_core::Credential::OAuth2("a".into())
    );
    // Editing without `auth` (e.g. from the API) does not turn it into a password account.
    let edited = NewAccount { display_name: "Ana G.".into(), ..new_account() };
    let b = svc.update_account(a.id, &edited, Some("pw")).await.unwrap();
    assert_eq!((b.auth, b.display_name.as_str()), (google, "Ana G."));
    assert!(matches!(svc.account_password(a.id).await, Err(Error::MissingPassword(_))));
    // Without a client ID the authorisation cannot start.
    assert!(matches!(
        svc.start_oauth(OAuthProvider::Microsoft, None).await,
        Err(Error::OAuth(rustlook_oauth::Error::MissingClientId("Microsoft")))
    ));
}
