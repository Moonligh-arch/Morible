use serde_json::{json, Value};
use sha1::{Digest, Sha1};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy)]
pub struct YouTubeClientProfile {
    pub key: &'static str,
    pub client_name: &'static str,
    pub client_version: &'static str,
    pub client_id: &'static str,
    pub user_agent: &'static str,
    pub os_name: Option<&'static str>,
    pub os_version: Option<&'static str>,
    pub device_make: Option<&'static str>,
    pub device_model: Option<&'static str>,
    pub android_sdk_version: Option<&'static str>,
    pub origin: &'static str,
    pub referer: &'static str,
    pub supports_cookie: bool,
}

pub const WEB_REMIX: YouTubeClientProfile = YouTubeClientProfile {
    key: "WEB_REMIX",
    client_name: "WEB_REMIX",
    client_version: "1.20260707.12.00",
    client_id: "67",
    user_agent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:140.0) Gecko/20100101 Firefox/140.0",
    os_name: None,
    os_version: None,
    device_make: None,
    device_model: None,
    android_sdk_version: None,
    origin: "https://music.youtube.com",
    referer: "https://music.youtube.com/",
    supports_cookie: true,
};

pub const ANDROID_VR_1_65_10: YouTubeClientProfile = YouTubeClientProfile {
    key: "ANDROID_VR_1_65_10",
    client_name: "ANDROID_VR",
    client_version: "1.65.10",
    client_id: "28",
    user_agent: "com.google.android.apps.youtube.vr.oculus/1.65.10 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip",
    os_name: Some("Android"),
    os_version: Some("12L"),
    device_make: Some("Oculus"),
    device_model: Some("Quest 3"),
    android_sdk_version: Some("32"),
    origin: "https://www.youtube.com",
    referer: "https://www.youtube.com/",
    supports_cookie: false,
};

pub const ANDROID_VR_1_61_48: YouTubeClientProfile = YouTubeClientProfile {
    key: "ANDROID_VR_1_61_48",
    client_name: "ANDROID_VR",
    client_version: "1.61.48",
    client_id: "28",
    user_agent: "com.google.android.apps.youtube.vr.oculus/1.61.48 (Linux; U; Android 12; en_US; Quest 3; Build/SQ3A.220605.009.A1; Cronet/132.0.6808.3)",
    os_name: Some("Android"),
    os_version: Some("12"),
    device_make: Some("Oculus"),
    device_model: Some("Quest 3"),
    android_sdk_version: Some("32"),
    origin: "https://www.youtube.com",
    referer: "https://www.youtube.com/",
    supports_cookie: false,
};

pub const ANDROID_VR_1_43_32: YouTubeClientProfile = YouTubeClientProfile {
    key: "ANDROID_VR_1_43_32",
    client_name: "ANDROID_VR",
    client_version: "1.43.32",
    client_id: "28",
    user_agent: "com.google.android.apps.youtube.vr.oculus/1.43.32 (Linux; U; Android 12; en_US; Quest 3; Build/SQ3A.220605.009.A1; Cronet/107.0.5284.2)",
    os_name: Some("Android"),
    os_version: Some("12"),
    device_make: Some("Oculus"),
    device_model: Some("Quest 3"),
    android_sdk_version: Some("32"),
    origin: "https://www.youtube.com",
    referer: "https://www.youtube.com/",
    supports_cookie: false,
};

pub const ANDROID_VR_NO_AUTH: YouTubeClientProfile = YouTubeClientProfile {
    key: "ANDROID_VR_NO_AUTH",
    client_name: "ANDROID_VR",
    client_version: "1.37",
    client_id: "28",
    user_agent: "com.google.android.apps.youtube.vr.oculus/1.37 (Linux; U; Android 12; en_US; Quest 3; Build/SQ3A.220605.009.A1; Cronet/107.0.5284.2)",
    os_name: Some("Android"),
    os_version: Some("12"),
    device_make: Some("Oculus"),
    device_model: Some("Quest 3"),
    android_sdk_version: Some("32"),
    origin: "https://www.youtube.com",
    referer: "https://www.youtube.com/",
    supports_cookie: false,
};

pub const VISIONOS: YouTubeClientProfile = YouTubeClientProfile {
    key: "VISIONOS",
    client_name: "VISIONOS",
    client_version: "0.1",
    client_id: "101",
    user_agent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15",
    os_name: Some("visionOS"),
    os_version: Some("1.3.21O771"),
    device_make: Some("Apple"),
    device_model: Some("RealityDevice14,1"),
    android_sdk_version: None,
    origin: "https://www.youtube.com",
    referer: "https://www.youtube.com/",
    supports_cookie: false,
};

pub const IOS: YouTubeClientProfile = YouTubeClientProfile {
    key: "IOS",
    client_name: "IOS",
    client_version: "21.26.4",
    client_id: "5",
    user_agent: "com.google.ios.youtube/21.26.4 (iPhone16,2; U; CPU iOS 18_3_2;)",
    os_name: Some("iPhone"),
    os_version: Some("18.3.2.22D82"),
    device_make: Some("Apple"),
    device_model: Some("iPhone16,2"),
    android_sdk_version: None,
    origin: "https://www.youtube.com",
    referer: "https://www.youtube.com/",
    supports_cookie: false,
};

pub const TVHTML5_SIMPLY: YouTubeClientProfile = YouTubeClientProfile {
    key: "TVHTML5_SIMPLY",
    client_name: "TVHTML5_SIMPLY",
    client_version: "1.0",
    client_id: "75",
    user_agent: "Mozilla/5.0 (ChromiumStylePlatform) Cobalt/Version",
    os_name: None,
    os_version: None,
    device_make: None,
    device_model: None,
    android_sdk_version: None,
    origin: "https://www.youtube.com",
    referer: "https://www.youtube.com/",
    supports_cookie: false,
};

pub const PLAYBACK_FALLBACK_CLIENTS: &[YouTubeClientProfile] = &[
    ANDROID_VR_1_65_10,
    ANDROID_VR_1_61_48,
    ANDROID_VR_1_43_32,
    ANDROID_VR_NO_AUTH,
    VISIONOS,
    IOS,
    TVHTML5_SIMPLY,
];

impl YouTubeClientProfile {
    pub fn api_url(&self, endpoint: &str) -> String {
        format!("{}/youtubei/v1/{}", self.origin, endpoint)
    }

    pub fn build_context(&self, visitor_data: Option<&str>, gl: &str, hl: &str) -> Value {
        let mut client = serde_json::Map::new();
        client.insert("clientName".into(), json!(self.client_name));
        client.insert("clientVersion".into(), json!(self.client_version));
        client.insert("gl".into(), json!(gl));
        client.insert("hl".into(), json!(hl));
        if let Some(v) = self.os_name {
            client.insert("osName".into(), json!(v));
        }
        if let Some(v) = self.os_version {
            client.insert("osVersion".into(), json!(v));
        }
        if let Some(v) = self.device_make {
            client.insert("deviceMake".into(), json!(v));
        }
        if let Some(v) = self.device_model {
            client.insert("deviceModel".into(), json!(v));
        }
        if let Some(v) = self.android_sdk_version {
            client.insert("androidSdkVersion".into(), json!(v));
        }
        if let Some(vd) = visitor_data.filter(|s| !s.trim().is_empty()) {
            client.insert("visitorData".into(), json!(vd));
        }
        json!({
            "client": Value::Object(client),
            "request": {
                "internalExperimentFlags": [],
                "useSsl": true
            },
            "user": {
                "lockedSafetyMode": false
            }
        })
    }

    pub fn apply_headers(
        &self,
        mut req: reqwest::RequestBuilder,
        cookie: Option<&str>,
        visitor_data: Option<&str>,
    ) -> reqwest::RequestBuilder {
        req = req
            .header("Content-Type", "application/json")
            .header("User-Agent", self.user_agent)
            .header("X-Goog-Api-Format-Version", "1")
            .header("X-YouTube-Client-Name", self.client_id)
            .header("X-YouTube-Client-Version", self.client_version)
            .header("X-Origin", self.origin)
            .header("Origin", self.origin)
            .header("Referer", self.referer);

        if let Some(vd) = visitor_data.filter(|s| !s.trim().is_empty()) {
            req = req.header("X-Goog-Visitor-Id", vd);
        }

        if self.supports_cookie {
            if let Some(raw_cookie) = cookie.map(str::trim).filter(|s| !s.is_empty()) {
                req = req.header("Cookie", raw_cookie);
                if let Some(sapisid) = extract_sapisid(raw_cookie) {
                    let ts = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    let mut hasher = Sha1::new();
                    hasher.update(format!("{} {} {}", ts, sapisid, self.origin).as_bytes());
                    let hash = hex::encode(hasher.finalize());
                    req = req
                        .header("Authorization", format!("SAPISIDHASH {}_{}", ts, hash))
                        .header("X-Goog-AuthUser", "0");
                }
            }
        }
        req
    }
}

pub fn extract_sapisid(cookie: &str) -> Option<String> {
    let mut fallback: Option<String> = None;
    for part in cookie.split(';') {
        let Some((name, val)) = part.trim().split_once('=') else {
            continue;
        };
        let key = name.trim();
        let v = val.trim();
        if v.is_empty() {
            continue;
        }
        if key == "SAPISID" {
            return Some(v.to_string());
        }
        if key == "__Secure-3PAPISID" {
            fallback = Some(v.to_string());
        }
    }
    fallback
}
