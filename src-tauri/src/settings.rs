//! 앱 설정(JSON 파일)과 API 토큰(Windows 자격 증명 관리자) 저장.
//! 토큰은 설정 파일·로그·IPC 응답에 절대 싣지 않는다.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

const KEYRING_SERVICE: &str = "cloudflare-workers-tray";
const KEYRING_USER: &str = "api-token";

/// Workers 무료 플랜의 일일 요청 한도.
pub const FREE_PLAN_DAILY_LIMIT: u64 = 100_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// 비어 있으면 토큰으로 접근 가능한 계정이 하나일 때 자동으로 채운다.
    pub account_id: String,
    pub refresh_minutes: u32,
    pub error_rate_threshold_pct: f64,
    /// 0이면 일일 한도 표시·경고를 끈다.
    pub daily_request_limit: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            account_id: String::new(),
            refresh_minutes: 5,
            error_rate_threshold_pct: 5.0,
            daily_request_limit: FREE_PLAN_DAILY_LIMIT,
        }
    }
}

impl Settings {
    pub fn validate(&self) -> Result<(), String> {
        let id = self.account_id.trim();
        if !id.is_empty() && !(id.len() == 32 && id.chars().all(|c| c.is_ascii_hexdigit())) {
            return Err("계정 ID는 16진수 32자리여야 합니다(비워 두면 자동 확인)".into());
        }
        if !(1..=1440).contains(&self.refresh_minutes) {
            return Err("새로고침 주기는 1~1440분 사이여야 합니다".into());
        }
        if !(self.error_rate_threshold_pct > 0.0 && self.error_rate_threshold_pct <= 100.0) {
            return Err("경고 오류율은 0보다 크고 100 이하여야 합니다".into());
        }
        Ok(())
    }

    pub fn normalized(mut self) -> Self {
        self.account_id = self.account_id.trim().to_ascii_lowercase();
        self
    }
}

/// 설정 파일을 읽는다. 파일이 없으면 기본값, 깨졌으면 기본값과 함께 경고 문구를 돌려준다.
pub fn load(path: &Path) -> (Settings, Option<String>) {
    match fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str::<Settings>(&text) {
            Ok(s) if s.validate().is_ok() => (s.normalized(), None),
            Ok(_) | Err(_) => (
                Settings::default(),
                Some(format!(
                    "설정 파일({})을 읽지 못해 기본값을 씁니다. 설정을 다시 저장하면 덮어씁니다.",
                    path.display()
                )),
            ),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Settings::default(), None),
        Err(e) => (
            Settings::default(),
            Some(format!("설정 파일을 열지 못해 기본값을 씁니다: {e}")),
        ),
    }
}

pub fn save(path: &Path, settings: &Settings) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("설정 폴더를 만들지 못했습니다: {e}"))?;
    }
    let text = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, text).map_err(|e| format!("설정을 쓰지 못했습니다: {e}"))?;
    fs::rename(&tmp, path).map_err(|e| format!("설정을 저장하지 못했습니다: {e}"))
}

fn entry() -> Result<keyring::Entry, String> {
    keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER).map_err(|e| e.to_string())
}

pub fn load_token() -> Result<Option<String>, String> {
    match entry()?.get_password() {
        Ok(t) => Ok(Some(t)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

pub fn store_token(token: &str) -> Result<(), String> {
    let token = token.trim();
    if token.is_empty() {
        return Err("토큰이 비어 있습니다".into());
    }
    if token.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("토큰에 공백이나 제어 문자가 들어 있습니다".into());
    }
    entry()?
        .set_password(token)
        .map_err(|e| format!("자격 증명 관리자에 저장하지 못했습니다: {e}"))
}

pub fn delete_token() -> Result<(), String> {
    match entry()?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(format!("토큰을 지우지 못했습니다: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid() {
        assert!(Settings::default().validate().is_ok());
    }

    #[test]
    fn validation_rules() {
        let ok = Settings::default();
        let bad_id = Settings { account_id: "xyz".into(), ..ok.clone() };
        assert!(bad_id.validate().is_err());
        let good_id = Settings { account_id: " 4A94C2B3FC75C604FEE2E16D4C4AA48F ".into(), ..ok.clone() };
        assert!(good_id.validate().is_ok());
        assert_eq!(good_id.normalized().account_id, "4a94c2b3fc75c604fee2e16d4c4aa48f");
        assert!(Settings { refresh_minutes: 0, ..ok.clone() }.validate().is_err());
        assert!(Settings { error_rate_threshold_pct: 0.0, ..ok.clone() }.validate().is_err());
        assert!(Settings { error_rate_threshold_pct: f64::NAN, ..ok }.validate().is_err());
    }

    #[test]
    fn load_save_roundtrip_and_corruption() {
        let dir = std::env::temp_dir().join(format!("cwt-test-{}", std::process::id()));
        let path = dir.join("settings.json");
        let _ = fs::remove_dir_all(&dir);

        let (s, warn) = load(&path);
        assert_eq!(s, Settings::default());
        assert!(warn.is_none(), "파일이 없으면 경고 없이 기본값");

        let custom = Settings { refresh_minutes: 15, ..Settings::default() };
        save(&path, &custom).unwrap();
        assert_eq!(load(&path), (custom, None));

        fs::write(&path, "{broken").unwrap();
        let (s, warn) = load(&path);
        assert_eq!(s, Settings::default());
        assert!(warn.is_some());

        // 예전 버전 파일처럼 필드가 빠져 있어도 기본값으로 채운다.
        fs::write(&path, r#"{"refresh_minutes": 10}"#).unwrap();
        assert_eq!(load(&path).0.refresh_minutes, 10);
        assert_eq!(load(&path).0.daily_request_limit, FREE_PLAN_DAILY_LIMIT);

        let _ = fs::remove_dir_all(&dir);
    }
}
