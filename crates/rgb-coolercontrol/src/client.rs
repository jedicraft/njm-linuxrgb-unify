use crate::error::{CoolerControlError, Result};
use crate::http::{basic_auth, encode_path_segment, request, HttpResponse};
use crate::protocol::{
    ChannelSetting, CreateTokenRequest, CreateTokenResponse, DevicesResponse, FunctionDto,
    FunctionsDto, Handshake, Profile, ProfilesDto, SettingManualRequest, SettingProfileUid,
    SettingsResponse, StatusResponse, ADMIN_USERNAME, DEFAULT_HOST, DEFAULT_PORT, SESSION_COOKIE,
    TOKEN_LABEL,
};
use serde::de::DeserializeOwned;
use serde::Serialize;

#[derive(Debug, Clone)]
pub struct CoolerControlClient {
    host: String,
    port: u16,
    token: Option<String>,
    session_cookie: Option<String>,
}

impl CoolerControlClient {
    pub fn new(host: impl Into<String>, port: u16) -> Self {
        Self {
            host: host.into(),
            port,
            token: None,
            session_cookie: None,
        }
    }

    pub fn loopback_default() -> Self {
        Self::new(DEFAULT_HOST, DEFAULT_PORT)
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn set_token(&mut self, token: impl Into<String>) {
        self.token = Some(token.into());
        self.session_cookie = None;
    }

    pub fn clear_auth(&mut self) {
        self.token = None;
        self.session_cookie = None;
    }

    pub fn token(&self) -> Option<&str> {
        self.token.as_deref()
    }

    pub fn handshake(&self) -> Result<Handshake> {
        self.get_json("/handshake", false)
    }

    pub fn detect(&self) -> Result<Handshake> {
        let handshake = self.handshake()?;
        if handshake.shake {
            Ok(handshake)
        } else {
            Err(CoolerControlError::msg(
                "CoolerControl handshake did not confirm the daemon",
            ))
        }
    }

    pub fn login(&mut self, password: &str) -> Result<()> {
        let auth = basic_auth(ADMIN_USERNAME, password);
        let response = self.send("POST", "/login", &[("Authorization", auth.as_str())], None)?;
        match response.status {
            200 => {
                let cookie = response
                    .cookies()
                    .into_iter()
                    .find(|(name, _)| name == SESSION_COOKIE)
                    .map(|(_, value)| value)
                    .ok_or_else(|| {
                        CoolerControlError::msg(
                            "CoolerControl login succeeded without a session cookie",
                        )
                    })?;
                self.session_cookie = Some(cookie);
                self.token = None;
                Ok(())
            }
            401 => Err(CoolerControlError::Unauthorized),
            429 => Err(CoolerControlError::Http {
                status: 429,
                body: response.text(),
            }),
            503 => Err(CoolerControlError::Http {
                status: 503,
                body: response.text(),
            }),
            status => Err(CoolerControlError::Http {
                status,
                body: response.text(),
            }),
        }
    }

    /// CoolerControl 5.2.1 accepts a login while the default password is still set.
    /// `/verify-session` then returns 401 until the password is changed in the web UI.
    pub fn verify_session(&self) -> Result<()> {
        let response = self.send("POST", "/verify-session", &[], None)?;
        let body = response.text();
        if response.status == 401 && default_password_blocks_session(&body) {
            return Err(CoolerControlError::PasswordChangeRequired {
                status: 401,
                ui_url: format!("http://{}:{}", self.host, self.port),
            });
        }
        self.expect_ok_status(&response)
    }

    pub fn create_write_token(&self) -> Result<CreateTokenResponse> {
        let body = CreateTokenRequest {
            label: TOKEN_LABEL.into(),
            write_access: true,
            expires_at: None,
        };
        self.post_json("/tokens", &body, true)
    }

    pub fn devices(&self) -> Result<DevicesResponse> {
        self.get_json("/devices", true)
    }

    pub fn status(&self) -> Result<StatusResponse> {
        self.get_json("/status", true)
    }

    pub fn settings(&self, device_uid: &str) -> Result<Vec<ChannelSetting>> {
        let path = format!(
            "/devices/{}/settings",
            encode_path_segment(device_uid)
        );
        let response: SettingsResponse = self.get_json(&path, true)?;
        Ok(response.settings)
    }

    pub fn profiles(&self) -> Result<Vec<Profile>> {
        let response: ProfilesDto = self.get_json("/profiles", true)?;
        Ok(response.profiles)
    }

    pub fn functions(&self) -> Result<Vec<FunctionDto>> {
        let response: FunctionsDto = self.get_json("/functions", true)?;
        Ok(response.functions)
    }

    pub fn default_function_uid(&self) -> Result<String> {
        let functions = self.functions()?;
        if let Some(function) = functions.iter().find(|function| function.uid == "0") {
            return Ok(function.uid.clone());
        }
        functions
            .first()
            .map(|function| function.uid.clone())
            .ok_or_else(|| CoolerControlError::msg("CoolerControl returned no functions"))
    }

    pub fn set_manual(&self, device_uid: &str, channel: &str, duty: u8) -> Result<()> {
        let path = format!(
            "/devices/{}/settings/{}/manual",
            encode_path_segment(device_uid),
            encode_path_segment(channel)
        );
        self.put_empty(&path, &SettingManualRequest { speed_fixed: duty })
    }

    pub fn set_profile(&self, device_uid: &str, channel: &str, profile_uid: &str) -> Result<()> {
        let path = format!(
            "/devices/{}/settings/{}/profile",
            encode_path_segment(device_uid),
            encode_path_segment(channel)
        );
        self.put_empty(
            &path,
            &SettingProfileUid {
                profile_uid: profile_uid.to_string(),
            },
        )
    }

    pub fn reset_channel(&self, device_uid: &str, channel: &str) -> Result<()> {
        let path = format!(
            "/devices/{}/settings/{}/reset",
            encode_path_segment(device_uid),
            encode_path_segment(channel)
        );
        self.put_empty_no_body(&path)
    }

    pub fn create_profile(&self, profile: &Profile) -> Result<()> {
        self.post_empty("/profiles", profile)
    }

    pub fn update_profile(&self, profile: &Profile) -> Result<()> {
        self.put_empty("/profiles", profile)
    }

    /// Create or update a Graph profile owned by rgb-master. Other profiles are left alone.
    pub fn upsert_owned_profile(&self, profile: &Profile) -> Result<()> {
        if !profile.is_rgb_master() {
            return Err(CoolerControlError::msg(
                "refusing to write a CoolerControl profile that rgb-master does not own",
            ));
        }
        let existing = self.profiles()?;
        if existing.iter().any(|item| item.uid == profile.uid) {
            let current = existing
                .iter()
                .find(|item| item.uid == profile.uid)
                .expect("uid present");
            if !current.is_rgb_master() {
                return Err(CoolerControlError::msg(
                    "refusing to overwrite a CoolerControl profile that rgb-master does not own",
                ));
            }
            self.update_profile(profile)
        } else {
            self.create_profile(profile)
        }
    }

    fn get_json<T: DeserializeOwned>(&self, path: &str, auth: bool) -> Result<T> {
        let response = self.send("GET", path, &[], None)?;
        self.decode(response, auth)
    }

    fn post_json<T: DeserializeOwned, B: Serialize>(
        &self,
        path: &str,
        body: &B,
        auth: bool,
    ) -> Result<T> {
        let encoded = serde_json::to_vec(body)?;
        let response = self.send(
            "POST",
            path,
            &[("Content-Type", "application/json")],
            Some(&encoded),
        )?;
        self.decode(response, auth)
    }

    fn post_empty<B: Serialize>(&self, path: &str, body: &B) -> Result<()> {
        let encoded = serde_json::to_vec(body)?;
        let response = self.send(
            "POST",
            path,
            &[("Content-Type", "application/json")],
            Some(&encoded),
        )?;
        self.expect_ok(response)
    }

    fn put_empty<B: Serialize>(&self, path: &str, body: &B) -> Result<()> {
        let encoded = serde_json::to_vec(body)?;
        let response = self.send(
            "PUT",
            path,
            &[("Content-Type", "application/json")],
            Some(&encoded),
        )?;
        self.expect_ok(response)
    }

    fn put_empty_no_body(&self, path: &str) -> Result<()> {
        let response = self.send("PUT", path, &[], None)?;
        self.expect_ok(response)
    }

    fn send(
        &self,
        method: &str,
        path: &str,
        extra: &[(&str, &str)],
        body: Option<&[u8]>,
    ) -> Result<HttpResponse> {
        let mut owned_headers: Vec<(String, String)> = extra
            .iter()
            .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
            .collect();
        if let Some(token) = &self.token {
            owned_headers.push(("Authorization".into(), format!("Bearer {token}")));
        } else if let Some(cookie) = &self.session_cookie {
            owned_headers.push(("Cookie".into(), format!("{SESSION_COOKIE}={cookie}")));
        }
        let header_refs: Vec<(&str, &str)> = owned_headers
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        request(&self.host, self.port, method, path, &header_refs, body)
    }

    fn decode<T: DeserializeOwned>(&self, response: HttpResponse, _auth: bool) -> Result<T> {
        self.expect_ok_status(&response)?;
        Ok(serde_json::from_slice(&response.body)?)
    }

    fn expect_ok(&self, response: HttpResponse) -> Result<()> {
        self.expect_ok_status(&response)
    }

    fn expect_ok_status(&self, response: &HttpResponse) -> Result<()> {
        if response.status == 401 && default_password_blocks_session(&response.text()) {
            return Err(CoolerControlError::PasswordChangeRequired {
                status: 401,
                ui_url: format!("http://{}:{}", self.host, self.port),
            });
        }
        match response.status {
            200 | 204 => Ok(()),
            401 => Err(CoolerControlError::Unauthorized),
            403 => Err(CoolerControlError::Forbidden(response.text())),
            status => Err(CoolerControlError::Http {
                status,
                body: response.text(),
            }),
        }
    }
}

fn default_password_blocks_session(body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    lower.contains("default password")
}
