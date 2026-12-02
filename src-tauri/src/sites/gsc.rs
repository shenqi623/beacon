use crate::config::{Secrets, Settings};
use crate::google::{ApiError, GoogleClient};
use crate::sites::gtm::StepResult;
use crate::sites::store::{Site, SiteOutputs};
use regex::Regex;
use serde_json::{json, Value};
use std::time::Duration;

const SITE_VERIFICATION_API: &str = "https://www.googleapis.com/siteVerification/v1";
const WEBMASTERS_API: &str = "https://www.googleapis.com/webmasters/v3";

fn encode_component(s: &str) -> String {
  let mut out = String::with_capacity(s.len() * 3);
  for b in s.bytes() {
    match b {
      b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\''
      | b'(' | b')' => out.push(b as char),
      _ => out.push_str(&format!("%{b:02X}")),
    }
  }
  out
}

fn site_path(site_url: &str) -> String {
  format!("{WEBMASTERS_API}/sites/{}", encode_component(site_url))
}

pub fn meta_tag(token: &str) -> String {
  format!(r#"<meta name="google-site-verification" content="{}" />"#, normalize_meta_token(token))
}

/// Google getToken(META) 可能返回裸令牌，也可能返回整段 `<meta ... content="令牌" />`。
/// 统一成 content 值，避免前端/提示语再包一层、校验时拿整段去比对。
pub fn normalize_meta_token(raw: &str) -> String {
  let t = raw.trim();
  if t.is_empty() {
    return String::new();
  }
  // 不含尖括号：已是裸令牌
  if !t.contains('<') {
    return t.to_string();
  }
  // 可能是整段 meta，或错误地双重包裹。取出所有 content=「不含 <」的值，取最后一个
  // （双重包裹时内层才是真令牌）。
  let Ok(re) = Regex::new(r#"(?is)\bcontent\s*=\s*["']([^"'<>]+)["']"#) else {
    return t.to_string();
  };
  let mut last = None;
  for cap in re.captures_iter(t) {
    if let Some(m) = cap.get(1) {
      let v = m.as_str().trim();
      if !v.is_empty() {
        last = Some(v.to_string());
      }
    }
  }
  last.unwrap_or_else(|| t.to_string())
}

pub fn html_has_verification_meta(html: &str, token: &str) -> bool {
  let token = normalize_meta_token(token);
  extract_verification_meta_contents(html)
    .iter()
    .any(|c| c == &token)
}

/// 从原始 HTML 提取所有 google-site-verification 的 content 值。
pub fn extract_verification_meta_contents(html: &str) -> Vec<String> {
  let mut found = Vec::new();
  let patterns = [
    r#"(?is)<meta\b[^>]*\bname\s*=\s*["']google-site-verification["'][^>]*\bcontent\s*=\s*["']([^"']+)["'][^>]*/?>"#,
    r#"(?is)<meta\b[^>]*\bcontent\s*=\s*["']([^"']+)["'][^>]*\bname\s*=\s*["']google-site-verification["'][^>]*/?>"#,
  ];
  for p in patterns {
    let Ok(re) = Regex::new(p) else { continue };
    for cap in re.captures_iter(html) {
      if let Some(m) = cap.get(1) {
        let v = m.as_str().trim().to_string();
        if !v.is_empty() && !found.iter().any(|x| x == &v) {
          found.push(v);
        }
      }
    }
  }
  found
}

pub async fn fetch_homepage_html(settings: &Settings, domain: &str) -> Result<String, String> {
  let url = format!("https://{domain}/");
  let client = GoogleClient::build_http(settings)?;
  let res = tokio::time::timeout(
    Duration::from_secs(15),
    client
      .get(&url)
      .header("accept", "text/html")
      .header(
        "user-agent",
        "Mozilla/5.0 (compatible; BeaconDeployCheck/1.0)",
      )
      .send(),
  )
  .await
  .map_err(|_| format!("无法访问 {url}：请求超时"))?
  .map_err(|e| format!("无法访问 {url}：{e}"))?;
  if !res.status().is_success() {
    return Err(format!("首页返回 HTTP {}，请确认网站可以访问", res.status()));
  }
  res
    .text()
    .await
    .map_err(|e| format!("读取首页失败：{e}"))
}

async fn is_site_verified(
  google: &GoogleClient,
  settings: &Settings,
  secrets: &Secrets,
  site_url: &str,
) -> Result<bool, String> {
  let url = format!("{SITE_VERIFICATION_API}/webResource");
  let v = google.api_get(settings, secrets, &url).await?;
  let items = v
    .get("items")
    .and_then(|i| i.as_array())
    .cloned()
    .unwrap_or_default();
  Ok(items.iter().any(|item| {
    item
      .get("site")
      .map(|site| {
        site.get("type").and_then(|t| t.as_str()) == Some("SITE")
          && site.get("identifier").and_then(|i| i.as_str()) == Some(site_url)
      })
      .unwrap_or(false)
  }))
}

/// 确保站点已有 META 令牌（content）；没有则向 Google 申请并规范化后返回。
pub async fn ensure_gsc_meta_token(
  google: &GoogleClient,
  settings: &Settings,
  secrets: &Secrets,
  site: &Site,
) -> Result<(String, SiteOutputs), String> {
  let site_url = format!("https://{}/", site.domain);
  let token = match site.outputs.gsc_meta_token.as_deref() {
    Some(t) if !t.trim().is_empty() => normalize_meta_token(t),
    _ => normalize_meta_token(&get_meta_token(google, settings, secrets, &site_url).await?),
  };
  if token.is_empty() {
    return Err("获取 META 验证令牌失败：令牌为空".into());
  }
  Ok((
    token.clone(),
    SiteOutputs {
      gsc_meta_token: Some(token),
      ..SiteOutputs::default()
    },
  ))
}

async fn get_meta_token(
  google: &GoogleClient,
  settings: &Settings,
  secrets: &Secrets,
  site_url: &str,
) -> Result<String, String> {
  let body = json!({
    "verificationMethod": "META",
    "site": { "type": "SITE", "identifier": site_url },
  });
  let v = google
    .api_json(
      settings,
      secrets,
      "POST",
      &format!("{SITE_VERIFICATION_API}/token"),
      Some(body),
      true,
    )
    .await
    .map_err(|e| e.message)?;
  v.get("token")
    .and_then(|t| t.as_str())
    .map(str::to_string)
    .ok_or_else(|| "获取 META 验证令牌失败：响应中没有 token".into())
}

async fn verify_site_meta(
  google: &GoogleClient,
  settings: &Settings,
  secrets: &Secrets,
  site_url: &str,
) -> Result<(), ApiError> {
  let body = json!({
    "site": { "type": "SITE", "identifier": site_url },
  });
  google
    .api_json(
      settings,
      secrets,
      "POST",
      &format!("{SITE_VERIFICATION_API}/webResource?verificationMethod=META"),
      Some(body),
      true,
    )
    .await
    .map(|_| ())
}

async fn get_optional(
  google: &GoogleClient,
  settings: &Settings,
  secrets: &Secrets,
  url: &str,
) -> Result<Option<Value>, String> {
  match google
    .api_json(settings, secrets, "GET", url, None, true)
    .await
  {
    Ok(v) => Ok(Some(v)),
    Err(err) if err.status == 403 || err.status == 404 => Ok(None),
    Err(err) => Err(err.message),
  }
}

async fn get_search_console_site(
  google: &GoogleClient,
  settings: &Settings,
  secrets: &Secrets,
  site_url: &str,
) -> Result<Option<Value>, String> {
  get_optional(google, settings, secrets, &site_path(site_url)).await
}

async fn add_search_console_site(
  google: &GoogleClient,
  settings: &Settings,
  secrets: &Secrets,
  site_url: &str,
) -> Result<(), String> {
  google
    .api_json(settings, secrets, "PUT", &site_path(site_url), None, true)
    .await
    .map(|_| ())
    .map_err(|e| e.message)
}

async fn is_sitemap_submitted(
  google: &GoogleClient,
  settings: &Settings,
  secrets: &Secrets,
  site_url: &str,
  sitemap_url: &str,
) -> Result<bool, String> {
  let url = format!(
    "{}/sitemaps/{}",
    site_path(site_url),
    encode_component(sitemap_url)
  );
  Ok(get_optional(google, settings, secrets, &url).await?.is_some())
}

async fn submit_sitemap(
  google: &GoogleClient,
  settings: &Settings,
  secrets: &Secrets,
  site_url: &str,
  sitemap_url: &str,
) -> Result<(), String> {
  let url = format!(
    "{}/sitemaps/{}",
    site_path(site_url),
    encode_component(sitemap_url)
  );
  google
    .api_json(settings, secrets, "PUT", &url, None, true)
    .await
    .map(|_| ())
    .map_err(|e| e.message)
}

pub async fn run_gsc_verify_step<F>(
  google: &GoogleClient,
  settings: &Settings,
  secrets: &Secrets,
  site: &Site,
  mut report_progress: F,
) -> Result<StepResult, String>
where
  F: FnMut(&str),
{
  let site_url = format!("https://{}/", site.domain);
  if is_site_verified(google, settings, secrets, &site_url).await? {
    return Ok(StepResult {
      status: "done",
      message: format!("{site_url} 已验证过所有权，无需重复验证"),
      outputs: SiteOutputs::default(),
    });
  }

  // 令牌应在「等待部署」步已下发；此处兜底申请，供旧任务继续。
  report_progress("正在确认 META 验证令牌…");
  let (token, outputs) = ensure_gsc_meta_token(google, settings, secrets, site).await?;
  let tag = meta_tag(&token);

  report_progress("正在抓取首页，确认验证 meta 仍在原始 HTML…");
  let html = fetch_homepage_html(settings, &site.domain).await?;
  if !html_has_verification_meta(&html, &token) {
    return Ok(StepResult {
      status: "waiting",
      message: format!(
        "首页缺少本账号的验证 meta。请与 GTM 代码一并写入后，点一次「检查部署与验证」。\n示例：{tag}"
      ),
      outputs,
    });
  }

  report_progress("首页已检测到验证 meta，正在向 Google 提交验证…");
  let max_attempts = settings.gsc_verify_max_attempts.max(1).min(5);
  let interval_sec = settings.gsc_verify_retry_interval_sec.max(1);
  for attempt in 1..=max_attempts {
    match verify_site_meta(google, settings, secrets, &site_url).await {
      Ok(()) => {
        return Ok(StepResult {
          status: "done",
          message: format!("已通过 META 方式验证 {site_url}（第 {attempt} 次尝试）"),
          outputs,
        });
      }
      Err(err) if err.status == 400 => {
        if attempt >= max_attempts {
          return Err(format!(
            "META 验证未通过（已试 {attempt} 次）。请确认原始 HTML 的 <head> 含有：{tag}（不要只放在客户端组件里）。Google 返回：{}",
            err.message
          ));
        }
        report_progress(&format!(
          "第 {attempt}/{max_attempts} 次 META 验证未通过，{interval_sec} 秒后重试（Google 返回：{}）",
          err.message
        ));
        tokio::time::sleep(Duration::from_secs(interval_sec)).await;
      }
      Err(err) => return Err(err.message),
    }
  }
  Err("META 验证多次仍未通过".into())
}

pub async fn run_gsc_add_step(
  google: &GoogleClient,
  settings: &Settings,
  secrets: &Secrets,
  site: &Site,
) -> Result<StepResult, String> {
  let site_url = format!("https://{}/", site.domain);
  let mut actions = Vec::new();

  let existing = get_search_console_site(google, settings, secrets, &site_url).await?;
  let permission = existing
    .as_ref()
    .and_then(|v| v.get("permissionLevel"))
    .and_then(|p| p.as_str());
  if let Some(level) = permission {
    if level != "siteUnverifiedUser" {
      actions.push(format!("{site_url} 已在 Search Console 中（{level}）"));
    } else {
      add_search_console_site(google, settings, secrets, &site_url).await?;
      actions.push(format!("已将 {site_url} 加入 Search Console"));
    }
  } else {
    add_search_console_site(google, settings, secrets, &site_url).await?;
    actions.push(format!("已将 {site_url} 加入 Search Console"));
  }

  if is_sitemap_submitted(google, settings, secrets, &site_url, &site.sitemap_url).await? {
    actions.push(format!("sitemap 已提交过（{}）", site.sitemap_url));
  } else {
    submit_sitemap(google, settings, secrets, &site_url, &site.sitemap_url).await?;
    actions.push(format!("已提交 sitemap（{}）", site.sitemap_url));
  }

  Ok(StepResult {
    status: "done",
    message: actions.join("；"),
    outputs: SiteOutputs::default(),
  })
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn detects_meta_tag_variants() {
    let token = "-UI_u3lwTgTLsWixOSBGH9UFi2LhuTzzgN-fmw";
    assert!(html_has_verification_meta(
      &format!(r#"<head><meta name="google-site-verification" content="{token}" /></head>"#),
      token
    ));
    assert!(html_has_verification_meta(
      &format!(r#"<meta content='{token}' name='google-site-verification'>"#),
      token
    ));
    assert!(!html_has_verification_meta(
      r#"<meta name="google-site-verification" content="-U_cd8n7iULzXtcOO3GO8oXra6AWGBjLiiVesqG-9aw" />"#,
      token
    ));
    let found = extract_verification_meta_contents(
      r#"<meta name="google-site-verification" content="-U_cd8n7iULzXtcOO3GO8oXra6AWGBjLiiVesqG-9aw" />"#,
    );
    assert_eq!(found, vec!["-U_cd8n7iULzXtcOO3GO8oXra6AWGBjLiiVesqG-9aw".to_string()]);
  }

  #[test]
  fn normalizes_google_full_meta_token() {
    let bare = "-U_cd8n7iULzXtcOO3GO8oXra6AWGBjLiiVesqG-9aw";
    assert_eq!(normalize_meta_token(bare), bare);
    assert_eq!(
      normalize_meta_token(
        r#"<meta name="google-site-verification" content="-U_cd8n7iULzXtcOO3GO8oXra6AWGBjLiiVesqG-9aw" />"#
      ),
      bare
    );
    assert_eq!(
      normalize_meta_token(
        r#"<meta name="google-site-verification" content="<meta name="google-site-verification" content="-U_cd8n7iULzXtcOO3GO8oXra6AWGBjLiiVesqG-9aw" />" />"#
      ),
      bare
    );
    assert_eq!(
      meta_tag(r#"<meta name="google-site-verification" content="-U_cd8n7iULzXtcOO3GO8oXra6AWGBjLiiVesqG-9aw" />"#),
      r#"<meta name="google-site-verification" content="-U_cd8n7iULzXtcOO3GO8oXra6AWGBjLiiVesqG-9aw" />"#
    );
    // 用整段 meta 当「期望令牌」去匹配页面时，应先剥成 content 再比
    assert!(html_has_verification_meta(
      r#"<head><meta name="google-site-verification" content="-U_cd8n7iULzXtcOO3GO8oXra6AWGBjLiiVesqG-9aw"></head>"#,
      r#"<meta name="google-site-verification" content="-U_cd8n7iULzXtcOO3GO8oXra6AWGBjLiiVesqG-9aw" />"#
    ));
  }
}
