//! Cloudflare REST v4 · GraphQL Analytics 클라이언트.
//! HTTP 왕복만 담당하고, 응답 해석은 `model`의 순수 함수에 맡긴다.

pub mod model;

use std::time::Duration;

use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::json;

pub use model::{
    Account, Analytics, ApiError, CustomDomain, Deployment, KvNamespace, Schedule, ScriptInfo,
    ScriptMetrics, ScriptSettings, ScriptSubdomain,
};

const API_BASE: &str = "https://api.cloudflare.com/client/v4";
const GRAPHQL_URL: &str = "https://api.cloudflare.com/client/v4/graphql";

/// 24시간 구간을 스크립트별 합계 · 시간대별 · 실행 상태별로, 그리고 오늘(UTC) 합계를
/// 한 번의 요청으로 가져온다.
const ANALYTICS_QUERY: &str = r#"
query WorkersTray($accountTag: string, $start: Time, $end: Time, $todayStart: Time) {
  viewer {
    accounts(filter: { accountTag: $accountTag }) {
      byScript: workersInvocationsAdaptive(limit: 1000, filter: { datetime_geq: $start, datetime_leq: $end }) {
        sum { requests errors subrequests }
        quantiles { cpuTimeP50 cpuTimeP99 }
        dimensions { scriptName }
      }
      byHour: workersInvocationsAdaptive(limit: 10000, filter: { datetime_geq: $start, datetime_leq: $end }) {
        sum { requests errors }
        dimensions { scriptName datetimeHour }
      }
      byStatus: workersInvocationsAdaptive(limit: 2000, filter: { datetime_geq: $start, datetime_leq: $end }) {
        sum { requests }
        dimensions { scriptName status }
      }
      today: workersInvocationsAdaptive(limit: 1000, filter: { datetime_geq: $todayStart, datetime_leq: $end }) {
        sum { requests }
        dimensions { scriptName }
      }
    }
  }
}
"#;

/// 토큰을 들고 있으므로 `Debug`를 구현하지 않는다(로그 유출 방지).
pub struct Client {
    http: reqwest::Client,
    token: String,
}

fn network(e: reqwest::Error) -> ApiError {
    ApiError::Network(e.without_url().to_string())
}

fn seg(s: &str) -> String {
    // 스크립트 이름은 [a-z0-9-_]라 사실상 그대로지만, 경로 주입을 막기 위해 걸러 둔다.
    s.chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c.to_string() } else { format!("%{:02X}", c as u32) })
        .collect()
}

impl Client {
    pub fn new(token: String) -> Result<Self, ApiError> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .user_agent(concat!("cloudflare-workers-tray/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(network)?;
        Ok(Self { http, token })
    }

    async fn get(&self, path: &str) -> Result<(u16, String), ApiError> {
        let resp = self
            .http
            .get(format!("{API_BASE}{path}"))
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(network)?;
        let status = resp.status().as_u16();
        let body = resp.text().await.map_err(network)?;
        Ok((status, body))
    }

    async fn get_result<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T, ApiError> {
        let (status, body) = self.get(path).await?;
        model::parse_envelope(status, &body)
    }

    pub async fn accounts(&self) -> Result<Vec<Account>, ApiError> {
        self.get_result("/accounts?per_page=50").await
    }

    pub async fn scripts(&self, account: &str) -> Result<Vec<ScriptInfo>, ApiError> {
        self.get_result(&format!("/accounts/{}/workers/scripts", seg(account))).await
    }

    pub async fn kv_namespaces(&self, account: &str) -> Result<Vec<KvNamespace>, ApiError> {
        self.get_result(&format!("/accounts/{}/storage/kv/namespaces?per_page=100", seg(account)))
            .await
    }

    pub async fn custom_domains(&self, account: &str) -> Result<Vec<CustomDomain>, ApiError> {
        self.get_result(&format!("/accounts/{}/workers/domains", seg(account))).await
    }

    pub async fn account_subdomain(&self, account: &str) -> Result<String, ApiError> {
        let s: model::AccountSubdomain =
            self.get_result(&format!("/accounts/{}/workers/subdomain", seg(account))).await?;
        Ok(s.subdomain)
    }

    pub async fn script_settings(&self, account: &str, script: &str) -> Result<ScriptSettings, ApiError> {
        let (status, body) = self
            .get(&format!("/accounts/{}/workers/scripts/{}/settings", seg(account), seg(script)))
            .await?;
        model::parse_script_settings(status, &body)
    }

    pub async fn script_subdomain(&self, account: &str, script: &str) -> Result<ScriptSubdomain, ApiError> {
        self.get_result(&format!("/accounts/{}/workers/scripts/{}/subdomain", seg(account), seg(script)))
            .await
    }

    pub async fn schedules(&self, account: &str, script: &str) -> Result<Vec<Schedule>, ApiError> {
        let s: model::Schedules = self
            .get_result(&format!("/accounts/{}/workers/scripts/{}/schedules", seg(account), seg(script)))
            .await?;
        Ok(s.schedules)
    }

    pub async fn deployments(&self, account: &str, script: &str) -> Result<Vec<Deployment>, ApiError> {
        let (status, body) = self
            .get(&format!("/accounts/{}/workers/scripts/{}/deployments", seg(account), seg(script)))
            .await?;
        model::parse_deployments(status, &body)
    }

    pub async fn analytics(
        &self,
        account: &str,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
        today_start: DateTime<Utc>,
    ) -> Result<Analytics, ApiError> {
        let fmt = |t: DateTime<Utc>| t.to_rfc3339_opts(SecondsFormat::Secs, true);
        let payload = json!({
            "query": ANALYTICS_QUERY,
            "variables": {
                "accountTag": account,
                "start": fmt(start),
                "end": fmt(end),
                "todayStart": fmt(today_start),
            }
        });
        let resp = self
            .http
            .post(GRAPHQL_URL)
            .bearer_auth(&self.token)
            .json(&payload)
            .send()
            .await
            .map_err(network)?;
        let status = resp.status().as_u16();
        let body = resp.text().await.map_err(network)?;
        model::parse_analytics(status, &body)
    }
}

#[cfg(test)]
mod tests {
    use super::seg;

    #[test]
    fn path_segment_escapes_separators() {
        assert_eq!(seg("my-worker_1"), "my-worker_1");
        assert_eq!(seg("../x"), "%2E%2E%2Fx");
    }
}
