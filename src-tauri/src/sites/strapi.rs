use crate::config::{Secrets, Settings};
use crate::google::GoogleClient;
use crate::sites::store::SiteOutputs;
use serde_json::json;

/// Strapi 写入成功后，延迟多久自动执行「检查部署与验证」
pub const STRAPI_AUTO_CHECK_DELAY_SECS: i64 = 150;

#[derive(Debug, Clone)]
pub struct StrapiPushResult {
  pub ok: bool,
  pub message: String,
}

fn normalize_base_url(raw: &str) -> String {
  raw.trim().trim_end_matches('/').to_string()
}

/// Beacon 存裸域名；Strapi 约定 `https://example.com`
pub fn site_domain_as_https(domain: &str) -> String {
  let d = domain.trim().trim_end_matches('/');
  if d.to_ascii_lowercase().starts_with("http://") || d.to_ascii_lowercase().starts_with("https://")
  {
    d.to_string()
  } else {
    format!("https://{d}")
  }
}

pub fn strapi_configured(settings: &Settings, secrets: &Secrets) -> bool {
  settings.strapi_enabled
    && !settings.strapi_base_url.trim().is_empty()
    && !secrets.strapi_api_token.trim().is_empty()
}

fn diagnose_prefix(
  settings: &Settings,
  url: &str,
  domain_https: &str,
  gtm_public_id: &str,
  meta_len: usize,
  via: &str,
) -> String {
  format!(
    "请求 PUT {url}\n\
     域名 {domain_https} · GTM {gtm_public_id} · META content 长度 {meta_len}\n\
     网络 {via}{}",
    if settings.proxy_enabled {
      format!("（配置代理 {}）", settings.proxy_url.trim())
    } else {
      String::new()
    }
  )
}

async fn put_once(
  settings: &Settings,
  secrets: &Secrets,
  url: &str,
  body: &serde_json::Value,
  force_direct: bool,
) -> Result<(u16, String), String> {
  let client = GoogleClient::build_http_opts(settings, force_direct)?;
  let res = client
    .put(url)
    .header(
      "Authorization",
      format!("Bearer {}", secrets.strapi_api_token.trim()),
    )
    .header("Content-Type", "application/json")
    .json(body)
    .send()
    .await
    .map_err(|e| e.to_string())?;
  let status = res.status().as_u16();
  let text = res.text().await.unwrap_or_default();
  Ok((status, text))
}

/// PUT /api/globals/tracking-by-domain
/// 若启用了代理且首次失败，会再直连重试一次（CMS 常不需要走 Google 代理）。
pub async fn push_tracking_by_domain(
  settings: &Settings,
  secrets: &Secrets,
  domain: &str,
  gtm_public_id: &str,
  google_site_verification: &str,
) -> StrapiPushResult {
  if !settings.strapi_enabled {
    return StrapiPushResult {
      ok: false,
      message: "未开启「调用接口自动填写」。请到配置页打开开关并保存。".into(),
    };
  }
  if !strapi_configured(settings, secrets) {
    return StrapiPushResult {
      ok: false,
      message: "自动填写未配置完整：请在配置页填写 Base URL 与 API Token 后保存。".into(),
    };
  }

  let domain_https = site_domain_as_https(domain);
  let meta = google_site_verification.trim();
  // 自定义路由 PUT /api/globals/tracking-by-domain：扁平 JSON（不要包 data）
  let url = format!(
    "{}/api/globals/tracking-by-domain",
    normalize_base_url(&settings.strapi_base_url)
  );
  let body = json!({
    "domain": domain_https,
    "gtmContainerId": gtm_public_id,
    "googleSiteVerification": meta,
  });

  // localhost / 内网地址经系统代理常会 502，首次直接走直连
  let base_is_local = {
    let host = url::Url::parse(&url)
      .ok()
      .and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase()))
      .unwrap_or_default();
    host == "localhost"
      || host == "127.0.0.1"
      || host == "::1"
      || host.ends_with(".local")
  };
  let first_force_direct = base_is_local || !settings.proxy_enabled;
  let via_first = if first_force_direct {
    "直连"
  } else {
    "经代理"
  };
  let prefix = |via: &str| {
    diagnose_prefix(
      settings,
      &url,
      &domain_https,
      gtm_public_id,
      meta.chars().count(),
      via,
    )
  };

  let first = put_once(settings, secrets, &url, &body, first_force_direct).await;
  match first {
    Ok((status, _text)) if (200..300).contains(&status) => {
      return StrapiPushResult {
        ok: true,
        message: format!(
          "已写入跟踪配置（HTTP {status}，{via_first}）。\n{}\n页面生效通常需 2–3 分钟；也可手动粘贴代码。",
          prefix(via_first)
        ),
      };
    }
    Ok((status, text)) => {
      let snippet = text.chars().take(400).collect::<String>();
      // 首次走代理失败时，再直连试一次
      if settings.proxy_enabled && !first_force_direct {
        match put_once(settings, secrets, &url, &body, true).await {
          Ok((s2, _t2)) if (200..300).contains(&s2) => {
            return StrapiPushResult {
              ok: true,
              message: format!(
                "已写入跟踪配置（HTTP {s2}，直连；代理下曾返回 HTTP {status}）。\n{}\n若长期如此，可考虑对 CMS 关闭代理。",
                prefix("直连")
              ),
            };
          }
          Ok((s2, t2)) => {
            let sn2 = t2.chars().take(400).collect::<String>();
            return StrapiPushResult {
              ok: false,
              message: format!(
                "写入未成功。\n{}\n代理响应 HTTP {status}{}{}\n直连重试 HTTP {s2}{}{}\n请核对 Token 是否有 Global update、CMS 是否存在匹配的 Site/Site Global，以及自定义路由是否优先于 core PUT /globals/:id。",
                prefix("代理→直连均失败"),
                if snippet.is_empty() { "" } else { "：" },
                snippet,
                if sn2.is_empty() { "" } else { "：" },
                sn2
              ),
            };
          }
          Err(e2) => {
            return StrapiPushResult {
              ok: false,
              message: format!(
                "写入未成功。\n{}\n代理响应 HTTP {status}{}{}\n直连重试网络错误：{e2}",
                prefix("代理失败后直连也失败"),
                if snippet.is_empty() { "" } else { "：" },
                snippet
              ),
            };
          }
        }
      }
      return StrapiPushResult {
        ok: false,
        message: format!(
          "写入未成功。\n{}\nHTTP {status}{}{}\n请核对 Token（需 Global update / Full access）、CMS 是否有匹配 Site.domain 的 Site Global；403 多为 Token 权限不足。",
          prefix(via_first),
          if snippet.is_empty() { "" } else { "：" },
          snippet
        ),
      };
    }
    Err(e) => {
      if settings.proxy_enabled && !first_force_direct {
        match put_once(settings, secrets, &url, &body, true).await {
          Ok((s2, _t2)) if (200..300).contains(&s2) => {
            return StrapiPushResult {
              ok: true,
              message: format!(
                "已写入跟踪配置（HTTP {s2}，直连；代理网络错误：{e}）。\n{}",
                prefix("直连")
              ),
            };
          }
          Ok((s2, t2)) => {
            let sn2 = t2.chars().take(400).collect::<String>();
            return StrapiPushResult {
              ok: false,
              message: format!(
                "写入未成功。\n{}\n代理网络错误：{e}\n直连重试 HTTP {s2}{}{}",
                prefix("代理网络失败→直连"),
                if sn2.is_empty() { "" } else { "：" },
                sn2
              ),
            };
          }
          Err(e2) => {
            return StrapiPushResult {
              ok: false,
              message: format!(
                "写入未成功。\n{}\n代理网络错误：{e}\n直连重试网络错误：{e2}\n若 CMS 在内网，请确认地址可达；若需代理才能访问 CMS，请检查代理软件。",
                prefix("代理与直连均网络失败")
              ),
            };
          }
        }
      }
      StrapiPushResult {
        ok: false,
        message: format!(
          "写入未成功。\n{}\n网络错误：{e}\n请确认 Base URL 可访问，或检查本机网络/防火墙。",
          prefix(via_first)
        ),
      }
    }
  }
}

/// 仅重试接口写入；成功且允许时安排一次性自动检查。
pub fn outputs_after_push(push: &StrapiPushResult, schedule_auto_check: bool) -> SiteOutputs {
  let do_schedule = schedule_auto_check && push.ok;
  let auto_check_at = if do_schedule {
    Some(
      (chrono::Utc::now() + chrono::Duration::seconds(STRAPI_AUTO_CHECK_DELAY_SECS)).to_rfc3339(),
    )
  } else {
    None
  };
  SiteOutputs {
    strapi_push_ok: Some(push.ok),
    strapi_push_message: Some(push.message.clone()),
    auto_check_at,
    auto_check_done: do_schedule,
    ..SiteOutputs::default()
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn normalizes_domain_to_https() {
    assert_eq!(site_domain_as_https("example.com"), "https://example.com");
    assert_eq!(
      site_domain_as_https("https://example.com/"),
      "https://example.com"
    );
  }
}
