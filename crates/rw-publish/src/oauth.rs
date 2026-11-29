//! Native installed-app authorization. The host owns the loopback listener and
//! displays the authorization URL only in response to the separate Connect click.
//! This module opens no browser and accepts no password, cookie or device profile.
use crate::{Account, AccountKind, Host, Platform, Result, Secret, identifier, now};
use anyhow::{Context, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::Method;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};
use url::Url;
use uuid::Uuid;
use zeroize::Zeroizing;

const GOOGLE: &[&str] = &[
    "https://www.googleapis.com/auth/youtube.upload",
    "https://www.googleapis.com/auth/youtube.readonly",
];
const LINKEDIN: &[&str] = &["openid", "profile", "w_member_social"];
/// Port in the registered redirect URI for the local LinkedIn client.
pub const LINKEDIN_LOCAL_PORT: u16 = 47613;

pub(crate) fn valid_public_client_id(id: &str) -> bool {
    (1..256).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
}

enum ClientAuthentication {
    NativePkce(Zeroizing<String>),
    LinkedinLocal,
}

pub struct Authorization {
    platform: Platform,
    public_client_id: String,
    callback: Url,
    state: String,
    client_auth: ClientAuthentication,
    url: Url,
    deadline: Instant,
}
impl Authorization {
    /// Pass the port of the native host's already-bound IPv4 loopback listener.
    pub fn begin(platform: Platform, public_client_id: &str, port: u16) -> Result<Self> {
        ensure!(port > 0, "invalid registered callback port");
        let callback = Url::parse(&format!("http://127.0.0.1:{port}/"))?;
        let verifier = Zeroizing::new(format!(
            "{}{}",
            Uuid::new_v4().simple(),
            Uuid::new_v4().simple()
        ));
        Self::start(
            platform, public_client_id, callback, ClientAuthentication::NativePkce(verifier),
        )
    }

    /// Standard authorization for a LinkedIn client registered on this machine.
    pub fn begin_linkedin_local(public_client_id: &str) -> Result<Self> {
        let callback = Url::parse(&format!("http://localhost:{LINKEDIN_LOCAL_PORT}/"))?;
        Self::start(
            Platform::Linkedin, public_client_id, callback, ClientAuthentication::LinkedinLocal,
        )
    }

    fn start(
        platform: Platform,
        public_client_id: &str,
        callback: Url,
        client_auth: ClientAuthentication,
    ) -> Result<Self> {
        ensure!(valid_public_client_id(public_client_id), "invalid registered public client");
        let (start, scopes) = match (platform, &client_auth) {
            (Platform::Youtube, ClientAuthentication::NativePkce(_)) =>
                ("https://accounts.google.com/o/oauth2/v2/auth", GOOGLE),
            (Platform::Linkedin, ClientAuthentication::NativePkce(_)) =>
                ("https://www.linkedin.com/oauth/native-pkce/authorization", LINKEDIN),
            (Platform::Linkedin, ClientAuthentication::LinkedinLocal) =>
                ("https://www.linkedin.com/oauth/v2/authorization", LINKEDIN),
            _ => anyhow::bail!("no registered OAuth adapter for this platform"),
        };
        let state = Uuid::new_v4().simple().to_string();
        let mut url = Url::parse(start)?;
        url.query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("client_id", public_client_id)
            .append_pair("redirect_uri", callback.as_str())
            .append_pair("scope", &scopes.join(" "))
            .append_pair("state", &state);
        if let ClientAuthentication::NativePkce(verifier) = &client_auth {
            url.query_pairs_mut()
                .append_pair("code_challenge_method", "S256")
                .append_pair("code_challenge", &URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())));
        }
        if platform == Platform::Youtube {
            url.query_pairs_mut().append_pair("access_type", "offline");
        }
        Ok(Self {
            platform,
            public_client_id: public_client_id.into(),
            callback,
            state,
            client_auth,
            url,
            deadline: Instant::now() + Duration::from_secs(600),
        })
    }
    pub fn authorization_url(&self) -> &Url {
        &self.url
    }
    /// The exact redirect URI also submitted when redeeming the authorization code.
    pub fn callback_url(&self) -> &Url {
        &self.callback
    }
    fn code(&self, callback: &Url) -> Result<Zeroizing<String>> {
        ensure!(
            Instant::now() < self.deadline
                && callback.origin() == self.callback.origin()
                && callback.path() == self.callback.path()
                && callback.username().is_empty()
                && callback.password().is_none()
                && callback.fragment().is_none(),
            "OAuth callback expired or destination mismatch"
        );
        let mut state = None;
        let mut code = None;
        for (k, v) in callback.query_pairs() {
            match k.as_ref() {
                "state" => ensure!(
                    state.replace(v.into_owned()).is_none(),
                    "duplicate OAuth state"
                ),
                "code" => ensure!(
                    code.replace(Zeroizing::new(v.into_owned())).is_none(),
                    "duplicate OAuth code"
                ),
                "error" => anyhow::bail!("sign-in was declined"),
                _ => (),
            }
        }
        ensure!(
            state.as_deref() == Some(self.state.as_str()),
            "OAuth state mismatch"
        );
        code.filter(|c| !c.is_empty() && c.len() <= 4096)
            .context("missing OAuth authorization code")
    }
}
#[derive(Deserialize)]
struct Received {
    access_token: String,
    expires_in: i64,
    token_type: Option<String>,
    scope: Option<String>,
    refresh_token: Option<String>,
}
impl Received {
    fn is_bearer(&self, platform: Platform) -> bool {
        // LinkedIn's native PKCE response documents access_token and expires_in.
        // If the provider does send a token type, it must be Bearer.
        match self.token_type.as_deref() {
            Some(kind) => kind.eq_ignore_ascii_case("bearer"),
            None => platform == Platform::Linkedin,
        }
    }
}

/// Translate only known provider errors. Response bodies can contain authorization
/// data and must never be forwarded to Studio, sessions, or logs.
fn check_google_token_response(response: &crate::transport::Reply) -> Result<()> {
    if (200..300).contains(&response.status) {
        return Ok(());
    }
    let body = response.json().unwrap_or_default();
    let reason = match body["error"].as_str() {
        Some("invalid_request") => match body["error_description"].as_str() {
            Some(
                "client_secret is missing."
                | "client_secret is missing"
                | "Missing required parameter: client_secret",
            ) => ": client_secret is missing",
            _ => ": invalid_request",
        },
        Some("invalid_client") => ": invalid_client",
        Some("invalid_grant") => ": invalid_grant",
        Some("unauthorized_client") => ": unauthorized_client",
        Some("invalid_scope") => ": invalid_scope",
        _ => "",
    };
    anyhow::bail!(
        "Google token endpoint returned HTTP {}{}",
        response.status,
        reason
    )
}

impl Host {
    fn add_google_client_secret(
        &self,
        form: &mut url::form_urlencoded::Serializer<'_, String>,
        client_id: &str,
    ) -> Result<()> {
        if let Some(credential) = self.vault.youtube_client_secret(client_id)? {
            form.append_pair("client_secret", &credential.0);
        }
        Ok(())
    }
    /// Single-use callback, called only by native connection code. Grants are
    /// bound to the platform's own identity response before any token is saved.
    pub fn finish_connect(
        &self,
        auth: Authorization,
        callback: &Url,
        application_approved: bool,
    ) -> Result<Account> {
        let code = auth.code(callback)?;
        let endpoint = match auth.platform {
            Platform::Youtube => "https://oauth2.googleapis.com/token",
            Platform::Linkedin => "https://www.linkedin.com/oauth/v2/accessToken",
            _ => anyhow::bail!("unsupported connection"),
        };
        let mut form = url::form_urlencoded::Serializer::new(String::new());
        form.append_pair("grant_type", "authorization_code")
            .append_pair("code", &code)
            .append_pair("redirect_uri", auth.callback.as_str())
            .append_pair("client_id", &auth.public_client_id);
        match &auth.client_auth {
            ClientAuthentication::NativePkce(verifier) => {
                form.append_pair("code_verifier", verifier);
            }
            ClientAuthentication::LinkedinLocal => {
                let credential = self.vault.linkedin_client_secret(&auth.public_client_id)?
                    .context("LinkedIn's local client registration is unavailable or does not match")?;
                form.append_pair("client_secret", &credential.0);
            }
        }
        if auth.platform == Platform::Youtube {
            self.add_google_client_secret(&mut form, &auth.public_client_id)?;
        }
        let form = form.finish();
        let requested_at = now();
        let r = self.http.send(
            Method::POST,
            &Url::parse(endpoint)?,
            None,
            crate::transport::Headers::from([(
                "content-type".into(),
                "application/x-www-form-urlencoded".into(),
            )]),
            form.into_bytes(),
        )?;
        if auth.platform == Platform::Youtube {
            check_google_token_response(&r)?;
        } else if matches!(auth.client_auth, ClientAuthentication::LinkedinLocal)
            && !(200..300).contains(&r.status)
        {
            let body = r.json().unwrap_or_default();
            let reason = match body["error"].as_str() {
                Some("invalid_client") => " (invalid_client)",
                Some("invalid_grant") => " (invalid_grant)",
                Some("invalid_redirect_uri") => " (invalid_redirect_uri)",
                Some("invalid_request") => " (invalid_request)",
                Some("unauthorized_client") => " (unauthorized_client)",
                _ => "",
            };
            anyhow::bail!("LinkedIn token endpoint returned HTTP {}{reason}", r.status);
        } else {
            r.success()?;
        }
        let bytes = Zeroizing::new(r.body);
        let grant: Received = serde_json::from_slice(&bytes)
            .map_err(|_| anyhow::anyhow!("invalid official OAuth grant"))?;
        ensure!(
            grant.is_bearer(auth.platform) && grant.expires_in > 0,
            "unsupported or expired grant"
        );
        let token = Secret::from_native_oauth(grant.access_token)?;
        let (url, requested, kind) = match auth.platform {
            Platform::Youtube => (
                "https://www.googleapis.com/youtube/v3/channels?part=id,snippet&mine=true",
                GOOGLE,
                AccountKind::Channel,
            ),
            Platform::Linkedin => (
                "https://api.linkedin.com/v2/userinfo",
                LINKEDIN,
                AccountKind::Member,
            ),
            _ => unreachable!(),
        };
        let r = self.http.send(
            Method::GET,
            &Url::parse(url)?,
            Some(&token),
            Default::default(),
            vec![],
        )?;
        if auth.platform == Platform::Youtube && !(200..300).contains(&r.status) {
            anyhow::bail!("Google channel lookup returned HTTP {}", r.status);
        }
        r.success()?;
        let v = r.json()?;
        let (id, name) = if auth.platform == Platform::Youtube {
            let items = v["items"]
                .as_array()
                .context("missing authorized channel")?;
            ensure!(
                items.len() == 1 && v["nextPageToken"].is_null(),
                "select a single authorized channel"
            );
            (&items[0]["id"], &items[0]["snippet"]["title"])
        } else {
            (&v["sub"], &v["name"])
        };
        let id = id
            .as_str()
            .filter(|s| identifier(s))
            .context("missing official account id")?;
        let display = name
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 512 && !s.chars().any(char::is_control))
            .unwrap_or(id);
        let scopes = grant
            .scope
            .map(|s| {
                s.split([' ', ','])
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_else(|| requested.iter().map(|s| s.to_string()).collect());
        let account = Account {
            platform: auth.platform,
            id: id.into(),
            display: display.into(),
            kind,
            application_approved,
            scopes,
            grant_expires_unix: requested_at
                .checked_add(grant.expires_in)
                .context("invalid grant expiry")?,
            price_usd_micros: None,
        };
        let _lock = self.lock(&account)?;
        let refresh = if auth.platform == Platform::Youtube {
            grant.refresh_token.map(Secret::from_native_oauth).transpose()?
        } else {
            None
        };
        self.replace_grant(&account, &auth.public_client_id, &token, refresh.as_ref())?;
        Ok(account)
    }
    /// The native host can refresh a previously connected Google grant. No
    /// upload action is performed or retried as part of token renewal.
    pub fn refresh_youtube(&self, account: &Account) -> Result<Account> {
        ensure!(
            account.platform == Platform::Youtube,
            "reconnect this provider with its official authorization flow"
        );
        let _lock = self.lock(account)?;
        self.check_connection(account)?;
        let (client, stored) = self.refresh_grant(account)?;
        let mut form = url::form_urlencoded::Serializer::new(String::new());
        form.append_pair("grant_type", "refresh_token")
            .append_pair("client_id", &client)
            .append_pair("refresh_token", &stored.0);
        self.add_google_client_secret(&mut form, &client)?;
        let form = form.finish();
        let r = self.http.send(
            Method::POST,
            &Url::parse("https://oauth2.googleapis.com/token")?,
            None,
            crate::transport::Headers::from([(
                "content-type".into(),
                "application/x-www-form-urlencoded".into(),
            )]),
            form.into_bytes(),
        )?;
        check_google_token_response(&r)?;
        let bytes = Zeroizing::new(r.body);
        let grant: Received = serde_json::from_slice(&bytes).context("invalid renewal response")?;
        ensure!(
            grant.is_bearer(Platform::Youtube) && grant.expires_in > 0,
            "invalid renewed grant"
        );
        let token = Secret::from_native_oauth(grant.access_token)?;
        crate::youtube::verify_account(self.http.as_ref(), &token, account)?;
        let mut updated = account.clone();
        updated.grant_expires_unix = now()
            .checked_add(grant.expires_in)
            .context("invalid renewed expiry")?;
        if let Some(scopes) = grant.scope {
            updated.scopes = scopes.split_whitespace().map(str::to_owned).collect();
        }
        let rotated = grant
            .refresh_token
            .map(Secret::from_native_oauth)
            .transpose()?;
        self.replace_grant(
            &updated,
            &client,
            &token,
            Some(rotated.as_ref().unwrap_or(&stored)),
        )?;
        Ok(updated)
    }
    pub fn disconnect(&self, account: &Account) -> Result<()> {
        let _lock = self.lock(account)?;
        self.disconnect_grant(account)
    }
}
