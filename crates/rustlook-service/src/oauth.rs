// SPDX-License-Identifier: GPL-3.0-or-later
//! OAuth 2.0 accounts: adding them, storing tokens and the current credential for IMAP/SMTP.

use crate::{Error, Result, Service};
use rustlook_core::config::OAuthConfig;
use rustlook_core::{Account, AuthMethod, Credential, NewAccount, OAuthProvider};
use rustlook_i18n::tr;
use rustlook_oauth::{Authorization, Client, Tokens};
use rustlook_secrets::SecretKind;

impl Service {
    /// Takes the client IDs from the configuration. Called at startup and when Preferences change.
    pub fn set_oauth_config(&self, config: &OAuthConfig) {
        let mut clients = self.oauth_clients.write().unwrap_or_else(|e| e.into_inner());
        clients.clear();
        for p in OAuthProvider::ALL {
            if let Some(app) = config.app(p)
                && let Ok(c) = Client::for_provider(p, &app.client_id, Some(&app.client_secret))
            {
                clients.insert(p, c);
            }
        }
    }

    /// Replaces a provider's client (tests with a fake provider).
    #[doc(hidden)]
    pub fn set_oauth_client(&self, provider: OAuthProvider, client: Client) {
        self.oauth_clients.write().unwrap_or_else(|e| e.into_inner()).insert(provider, client);
    }

    /// Is there a client ID for this provider?
    pub fn oauth_available(&self, provider: OAuthProvider) -> bool {
        self.oauth_clients.read().unwrap_or_else(|e| e.into_inner()).contains_key(&provider)
    }

    pub(crate) fn oauth_client(&self, provider: OAuthProvider) -> Result<Client> {
        self.oauth_clients
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&provider)
            .cloned()
            .ok_or(Error::OAuth(rustlook_oauth::Error::MissingClientId(provider.label())))
    }

    /// Starts the authorisation: open [`Authorization::url`] in the browser and then call
    /// [`Authorization::finish`].
    pub async fn start_oauth(
        &self,
        provider: OAuthProvider,
        email: Option<&str>,
    ) -> Result<Authorization> {
        Ok(Authorization::start(self.oauth_client(provider)?, email).await?)
    }

    /// Adds an OAuth account with the tokens obtained.
    pub async fn add_oauth_account(&self, new: &NewAccount, tokens: &Tokens) -> Result<Account> {
        if !matches!(new.auth, AuthMethod::OAuth { .. }) {
            return Err(rustlook_core::Error::Invalid(tr("the account is not OAuth").into()).into());
        }
        new.validate()?;
        let account = self.store().create_account(new)?;
        if let Err(e) = self.save_tokens(&account, tokens).await {
            let _ = self.store().delete_account(account.id);
            return Err(e);
        }
        Ok(account)
    }

    /// Stores new tokens (adding or reauthorising an account).
    pub async fn save_tokens(&self, account: &Account, tokens: &Tokens) -> Result<()> {
        let json = serde_json::to_string(tokens).expect("Tokens always serialises");
        let label = format!("Rustlook: {} (OAuth)", account.email);
        self.secrets
            .set(&SecretKind::OAuthTokens { account_id: account.id }, &label, &json)
            .await?;
        Ok(())
    }

    /// Current credential: the password, or the access token (renewed if needed).
    pub async fn account_credential(&self, account: &Account) -> Result<Credential> {
        let provider = match account.auth {
            AuthMethod::Password => {
                return Ok(Credential::Password(self.account_password(account.id).await?));
            }
            AuthMethod::OAuth { provider } => provider,
        };
        // One refresh at a time: that way two syncs do not spend the same token.
        let _guard = self.oauth_refresh.lock().await;
        let kind = SecretKind::OAuthTokens { account_id: account.id };
        let json = self.secrets.get(&kind).await?.ok_or(Error::MissingPassword(account.id))?;
        let tokens: Tokens =
            serde_json::from_str(&json).map_err(|_| Error::MissingPassword(account.id))?;
        if !tokens.needs_refresh(chrono::Utc::now()) {
            return Ok(Credential::OAuth2(tokens.access_token));
        }
        let refresh = tokens.refresh_token.as_deref().ok_or(Error::ReauthRequired(account.id))?;
        let fresh = match rustlook_oauth::refresh(&self.oauth_client(provider)?, refresh).await {
            Ok(t) => t,
            // invalid_grant: the user revoked access or it expired; it must be authorised again.
            Err(rustlook_oauth::Error::Provider(m)) if m.starts_with("invalid_grant") => {
                return Err(Error::ReauthRequired(account.id));
            }
            Err(e) => return Err(e.into()),
        };
        self.save_tokens(account, &fresh).await?;
        tracing::debug!(account = account.id, "OAuth token renewed");
        Ok(Credential::OAuth2(fresh.access_token))
    }
}
