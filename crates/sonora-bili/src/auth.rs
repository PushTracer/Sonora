use std::collections::HashMap;

use qrcode::render::svg;
use qrcode::QrCode;
use reqwest::header::SET_COOKIE;
use serde::Deserialize;
use sonora_shared::{AccountInfo, CookieRefreshStatus, QrSession, SonoraError, VipInfo};
use url::Url;

use crate::client::{now_unix_secs, BiliClient, BiliCredentials, BiliEnvelope, WbiKeys};

#[derive(Debug)]
#[allow(
    clippy::large_enum_variant,
    reason = "One result per login poll, returned directly to the caller"
)]
pub enum QrPollOutcome {
    Waiting,
    Scanned,
    Expired,
    Success {
        account: AccountInfo,
        credentials: BiliCredentials,
    },
}

#[derive(Debug, Deserialize)]
struct QrGenerateData {
    url: String,
    qrcode_key: String,
}

#[derive(Debug, Deserialize)]
struct QrPollData {
    #[serde(default, deserialize_with = "crate::client::null_default")]
    url: String,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    refresh_token: String,
    code: i64,
}

#[derive(Debug, Deserialize)]
struct NavData {
    #[serde(
        rename = "isLogin",
        default,
        deserialize_with = "crate::client::null_default"
    )]
    is_login: bool,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    mid: i64,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    uname: String,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    face: String,
    #[serde(
        rename = "vipStatus",
        default,
        deserialize_with = "crate::client::null_default"
    )]
    vip_status: i32,
    #[serde(
        rename = "vipType",
        default,
        deserialize_with = "crate::client::null_default"
    )]
    vip_type: i32,
    #[serde(default)]
    vip_label: Option<VipLabelData>,
    #[serde(default)]
    wbi_img: Option<WbiImgData>,
}

#[derive(Debug, Deserialize)]
struct VipLabelData {
    #[serde(default, deserialize_with = "crate::client::null_default")]
    text: String,
}

#[derive(Debug, Deserialize)]
struct WbiImgData {
    img_url: String,
    sub_url: String,
}

#[derive(Debug, Deserialize)]
struct CookieInfoData {
    #[serde(default)]
    refresh: bool,
    #[serde(default)]
    timestamp: Option<i64>,
}

impl BiliClient {
    pub async fn generate_qr(&self) -> Result<QrSession, SonoraError> {
        let url = self.passport_url("/x/passport-login/web/qrcode/generate");
        let data: QrGenerateData = self.get_json(&url).await?;

        let code = QrCode::new(data.url.as_bytes())
            .map_err(|e| SonoraError::Internal(format!("QR generation failed: {e}")))?;
        let svg_str = code
            .render::<svg::Color>()
            .min_dimensions(220, 220)
            .quiet_zone(true)
            .dark_color(svg::Color("#11131a"))
            .light_color(svg::Color("#ffffff"))
            .build();

        Ok(QrSession {
            qrcode_key: data.qrcode_key,
            url: data.url,
            svg: svg_str,
        })
    }

    pub async fn poll_qr(&self, qrcode_key: &str) -> Result<QrPollOutcome, SonoraError> {
        let poll_url = self.passport_url(&format!(
            "/x/passport-login/web/qrcode/poll?qrcode_key={}",
            urlencoding::encode(qrcode_key)
        ));
        let resp = self.send_get_raw_with_creds(&poll_url, None).await?;
        let set_cookie_headers: Vec<String> = resp
            .headers()
            .get_all(SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok().map(String::from))
            .collect();

        if !resp.status().is_success() {
            return Err(SonoraError::Network(format!(
                "QR poll returned HTTP {}",
                resp.status()
            )));
        }

        let env: BiliEnvelope<QrPollData> = resp.json().await.map_err(|e| {
            SonoraError::Network(format!("invalid QR poll JSON: {}", e.without_url()))
        })?;
        if env.code != 0 {
            return Err(SonoraError::Api {
                code: env.code,
                message: env.message,
            });
        }
        let data = env.data.ok_or_else(|| SonoraError::Api {
            code: -1,
            message: "empty QR poll payload".into(),
        })?;

        match data.code {
            86101 => Ok(QrPollOutcome::Waiting),
            86090 => Ok(QrPollOutcome::Scanned),
            86038 => Ok(QrPollOutcome::Expired),
            0 => {
                let creds =
                    extract_credentials(&set_cookie_headers, &data.url, &data.refresh_token)?;
                // Verify account profile using the newly minted credentials WITHOUT mutating
                // shared client credentials yet; caller commits atomically after cancel/epoch check.
                let (account_opt, _) = self.fetch_nav_with_credentials(Some(&creds)).await?;
                let account = account_opt.ok_or(SonoraError::AuthRequired)?;
                Ok(QrPollOutcome::Success {
                    account,
                    credentials: creds,
                })
            }
            other => Err(SonoraError::Api {
                code: other,
                message: format!("unexpected QR poll status {other}"),
            }),
        }
    }

    /// Queries `/x/web-interface/nav`, refreshes cached WBI keys, and returns account + VIP info.
    pub async fn fetch_nav(&self) -> Result<(Option<AccountInfo>, Option<WbiKeys>), SonoraError> {
        let creds = self.get_credentials().await;
        self.fetch_nav_with_credentials(creds.as_ref()).await
    }

    pub async fn fetch_nav_with_credentials(
        &self,
        creds: Option<&BiliCredentials>,
    ) -> Result<(Option<AccountInfo>, Option<WbiKeys>), SonoraError> {
        let nav_url = self.api_url("/x/web-interface/nav");
        let resp = self.send_get_raw_with_creds(&nav_url, creds).await?;
        if !resp.status().is_success() {
            return Err(SonoraError::Network(format!(
                "nav request returned HTTP {}",
                resp.status()
            )));
        }
        let env: BiliEnvelope<NavData> = resp
            .json()
            .await
            .map_err(|e| SonoraError::Network(format!("invalid nav JSON: {}", e.without_url())))?;

        // Note: Bilibili returns code=-101 with data containing wbi_img when not logged in.
        let Some(data) = env.data else {
            return Ok((None, None));
        };

        let wbi_keys = if let Some(wbi) = data.wbi_img {
            self.set_wbi_keys_from_urls(&wbi.img_url, &wbi.sub_url)
                .await
        } else {
            None
        };

        if env.code != 0 || !data.is_login {
            return Ok((None, wbi_keys));
        }

        let account = AccountInfo {
            mid: data.mid,
            uname: data.uname,
            face_url: normalize_https(&data.face),
            face_hash: None,
            vip: VipInfo {
                status: data.vip_status,
                vip_type: data.vip_type,
                label: data.vip_label.map(|v| v.text).unwrap_or_default(),
            },
            updated_at: now_unix_secs() as i64,
        };
        Ok((Some(account), wbi_keys))
    }

    pub async fn check_cookie_refresh(&self) -> Result<CookieRefreshStatus, SonoraError> {
        let url = self.passport_url("/x/passport-login/web/cookie/info");
        let data: CookieInfoData = self.get_json(&url).await?;
        Ok(CookieRefreshStatus {
            needs_refresh: data.refresh,
            timestamp: data.timestamp,
        })
    }
}

fn extract_credentials(
    set_cookies: &[String],
    fallback_url: &str,
    refresh_token: &str,
) -> Result<BiliCredentials, SonoraError> {
    let mut map: HashMap<String, String> = HashMap::new();
    for header in set_cookies {
        if let Some(kv) = header.split(';').next() {
            if let Some((k, v)) = kv.split_once('=') {
                map.insert(k.trim().to_string(), v.trim().to_string());
            }
        }
    }

    if let Ok(parsed) = Url::parse(fallback_url) {
        for (k, v) in parsed.query_pairs() {
            map.entry(k.into_owned()).or_insert_with(|| v.into_owned());
        }
    }

    let sessdata = map.remove("SESSDATA").unwrap_or_default();
    let bili_jct = map.remove("bili_jct").unwrap_or_default();
    let dede_user_id = map.remove("DedeUserID").unwrap_or_default();
    let dede_user_id_ck_md5 = map.remove("DedeUserID__ckMd5").unwrap_or_default();

    if sessdata.is_empty() || bili_jct.is_empty() {
        return Err(SonoraError::Internal(
            "login succeeded but required session cookies were missing".into(),
        ));
    }

    Ok(BiliCredentials {
        sessdata,
        bili_jct,
        dede_user_id,
        dede_user_id_ck_md5,
        refresh_token: refresh_token.to_string(),
    })
}

fn normalize_https(url: &str) -> String {
    if let Some(rest) = url.strip_prefix("//") {
        format!("https://{rest}")
    } else if let Some(rest) = url.strip_prefix("http://") {
        format!("https://{rest}")
    } else {
        url.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_credentials_from_set_cookie_and_url_fallback() {
        let headers = vec![
            "SESSDATA=abc123; Domain=.bilibili.com; Path=/; HttpOnly".to_string(),
            "bili_jct=csrf999; Domain=.bilibili.com; Path=/".to_string(),
        ];
        let fallback = "https://passport.biligame.com/x/passport-login/web/crossDomain?DedeUserID=42&DedeUserID__ckMd5=md5val";
        let creds = extract_credentials(&headers, fallback, "rt_token").unwrap();
        assert_eq!(creds.sessdata, "abc123");
        assert_eq!(creds.bili_jct, "csrf999");
        assert_eq!(creds.dede_user_id, "42");
        assert_eq!(creds.dede_user_id_ck_md5, "md5val");
        assert_eq!(creds.refresh_token, "rt_token");
    }
}
