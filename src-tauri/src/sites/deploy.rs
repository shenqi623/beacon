use crate::config::{Secrets, Settings};
use crate::google::GoogleClient;
use crate::sites::gsc::{
  ensure_gsc_meta_token, extract_verification_meta_contents, fetch_homepage_html,
  html_has_verification_meta, meta_tag,
};
use crate::sites::gtm::StepResult;
use crate::sites::store::{Site, SiteOutputs};
use crate::sites::strapi::{
  push_tracking_by_domain, strapi_configured, STRAPI_AUTO_CHECK_DELAY_SECS,
};
use regex::Regex;
use std::collections::BTreeSet;
use std::sync::OnceLock;
use std::time::Duration;

fn manual_install_reminder(public_id: &str, token: &str) -> String {
  let tag = meta_tag(token);
  format!(
    "—— 手动粘贴（自动写入成功与否都请保留）——\n\
     1) GTM：详情页复制 head script + body noscript（容器 {public_id}）\n\
     2) META：\n{tag}\n\
     须出现在「查看网页源代码」；完成后点「检查部署与验证」。"
  )
}

fn with_strapi_outputs(
  meta: SiteOutputs,
  push_ok: Option<bool>,
  push_msg: Option<String>,
  // 仅当尚未用过一次性自动检查时可为 true
  schedule_auto_check: bool,
) -> SiteOutputs {
  let do_schedule = schedule_auto_check && push_ok == Some(true);
  let auto_check_at = if do_schedule {
    Some(
      (chrono::Utc::now() + chrono::Duration::seconds(STRAPI_AUTO_CHECK_DELAY_SECS)).to_rfc3339(),
    )
  } else {
    None
  };
  SiteOutputs {
    strapi_push_ok: push_ok,
    strapi_push_message: push_msg,
    auto_check_at,
    // 安排过一次即标记，后续 deploy_check / 重试不再重复计时
    auto_check_done: meta.auto_check_done || do_schedule,
    ..meta
  }
}

#[derive(Debug, Clone)]
pub struct PageGtmCheck {
  pub ok: bool,
  pub message: String,
}

#[derive(Debug, Clone)]
struct GtmInstallScan {
  ids: Vec<String>,
  /// 真实 HTML 中的经典 GTM bootstrap（非 Next.js RSC 飞行数据）
  has_bootstrap_script: bool,
  /// 真实 HTML 中的 noscript iframe
  has_noscript_iframe: bool,
  /// Google 要求 body 后到 GTM 之间只能有 HTML 注释；Next 的 `<div hidden>` 会导致验证失败
  body_gtm_immediate: bool,
}

fn gtm_id_re() -> &'static Regex {
  static RE: OnceLock<Regex> = OnceLock::new();
  RE.get_or_init(|| Regex::new(r"GTM-[A-Z0-9]{6,12}").expect("gtm id regex"))
}

fn script_re() -> &'static Regex {
  static RE: OnceLock<Regex> = OnceLock::new();
  RE.get_or_init(|| {
    Regex::new(r"(?is)<script\b[^>]*>(.*?)</script>").expect("script regex")
  })
}

fn noscript_re() -> &'static Regex {
  static RE: OnceLock<Regex> = OnceLock::new();
  RE.get_or_init(|| {
    Regex::new(r"(?is)<noscript\b[^>]*>(.*?)</noscript>").expect("noscript regex")
  })
}

/// 去掉 Next.js App Router 的 RSC/flight 载荷，避免把序列化字符串里的 GTM-ID 当成已安装。
fn strip_next_flight_scripts(html: &str) -> String {
  let mut out = String::with_capacity(html.len());
  let mut last = 0;
  for cap in script_re().captures_iter(html) {
    let full = cap.get(0).unwrap();
    let body = cap.get(1).map(|m| m.as_str()).unwrap_or("");
    let is_flight = body.contains("__next_f")
      || body.contains("self.__next_f")
      || body.contains("$Sreact")
      || (body.contains("\\\"$\\\"") && body.contains("googletagmanager"));
    out.push_str(&html[last..full.start()]);
    if !is_flight {
      out.push_str(full.as_str());
    } else {
      out.push_str("<!--beacon:stripped-next-flight-->");
    }
    last = full.end();
  }
  out.push_str(&html[last..]);
  out
}

fn extract_gtm_public_ids(text: &str) -> Vec<String> {
  gtm_id_re()
    .find_iter(text)
    .map(|m| m.as_str().to_string())
    .collect::<BTreeSet<_>>()
    .into_iter()
    .collect()
}

fn scan_gtm_install(html: &str, public_id: &str) -> GtmInstallScan {
  let cleaned = strip_next_flight_scripts(html);
  let ids = extract_gtm_public_ids(html);

  let mut has_bootstrap_script = false;
  for cap in script_re().captures_iter(&cleaned) {
    let body = cap.get(1).map(|m| m.as_str()).unwrap_or("");
    if body.contains("__next_f") || body.contains("$Sreact") {
      continue;
    }
    let has_id = body.contains(public_id);
    let looks_like_gtm = body.contains("googletagmanager.com/gtm.js")
      || body.contains("(function(w,d,s,l,i)")
      || body.contains("function(w,d,s,l,i)");
    if has_id && looks_like_gtm {
      has_bootstrap_script = true;
      break;
    }
    // <script src="https://www.googletagmanager.com/gtm.js?id=GTM-XXX">
    let full = cap.get(0).map(|m| m.as_str()).unwrap_or("");
    if full.contains("googletagmanager.com/gtm.js") && full.contains(public_id) {
      has_bootstrap_script = true;
      break;
    }
  }

  // 也检查无 body 的 src script 开标签
  if !has_bootstrap_script {
    let src_re = Regex::new(
      r#"(?is)<script\b[^>]*src=["'][^"']*googletagmanager\.com/gtm\.js\?id=GTM-[A-Z0-9]+[^"']*["'][^>]*>"#,
    )
    .expect("src script regex");
    has_bootstrap_script = src_re
      .find_iter(&cleaned)
      .any(|m| m.as_str().contains(public_id));
  }

  let mut has_noscript_iframe = false;
  for cap in noscript_re().captures_iter(&cleaned) {
    let body = cap.get(1).map(|m| m.as_str()).unwrap_or("");
    if body.contains("googletagmanager.com/ns.html") && body.contains(public_id) {
      has_noscript_iframe = true;
      break;
    }
  }

  let body_gtm_immediate = body_gtm_is_immediate(&cleaned, public_id);

  GtmInstallScan {
    ids,
    has_bootstrap_script,
    has_noscript_iframe,
    body_gtm_immediate,
  }
}

/// Google Search Console 文档：body 开始标签后到 Tag Manager 代码之间，除注释外不能有其他内容。
fn body_gtm_is_immediate(html: &str, public_id: &str) -> bool {
  let Some(body_cap) = Regex::new(r"(?is)<body\b[^>]*>")
    .ok()
    .and_then(|re| re.find(html))
  else {
    return false;
  };
  let after = &html[body_cap.end()..];
  // 找到第一个属于本容器的 GTM 标记（noscript 或 script）
  let noscript_pat = format!(
    r"(?is)<noscript\b[^>]*>[\s\S]*?googletagmanager\.com/ns\.html\?id={}",
    regex::escape(public_id)
  );
  let script_pat = format!(
    r"(?is)<script\b[^>]*>[\s\S]*?(?:googletagmanager\.com/gtm\.js|\(function\(w,d,s,l,i\))[\s\S]*?{}[\s\S]*?</script>",
    regex::escape(public_id)
  );
  let ns_re = Regex::new(&noscript_pat).ok();
  let sc_re = Regex::new(&script_pat).ok();
  let ns_pos = ns_re.and_then(|re| re.find(after).map(|m| m.start()));
  let sc_pos = sc_re.and_then(|re| re.find(after).map(|m| m.start()));
  let gtm_pos = match (ns_pos, sc_pos) {
    (Some(a), Some(b)) => Some(a.min(b)),
    (Some(a), None) => Some(a),
    (None, Some(b)) => Some(b),
    (None, None) => None,
  };
  let Some(pos) = gtm_pos else {
    return false;
  };
  let between = after[..pos].trim();
  if between.is_empty() {
    return true;
  }
  // 只允许 HTML 注释与空白
  let only_comments = Regex::new(r"(?is)^(?:\s*|<!--.*?-->)*$").expect("comment gap regex");
  only_comments.is_match(between)
}

fn describe_scan(public_id: &str, scan: &GtmInstallScan) -> String {
  let others: Vec<&String> = scan.ids.iter().filter(|id| id.as_str() != public_id).collect();
  let other_note = if others.is_empty() {
    String::new()
  } else {
    format!(
      " 页面上还能看到其他 GTM：{}。",
      others
        .iter()
        .map(|s| s.as_str())
        .collect::<Vec<_>>()
        .join("、")
    )
  };

  if scan.has_bootstrap_script && scan.has_noscript_iframe {
    if scan.body_gtm_immediate {
      return format!("已在首页检测到完整 GTM 安装代码（含 {public_id}）。{other_note}");
    }
    // Next.js 常在 body 后插入 hidden div；GSC 已改用 META，此处仅提示，不阻断部署检测。
    return format!(
      "已在首页检测到 {public_id} 的 script 与 noscript（body 后有额外节点，不影响当前 META 验证流程）。{other_note}"
    );
  }

  if !scan.ids.iter().any(|id| id == public_id) {
    if others.is_empty() {
      return format!(
        "首页 HTML 中未找到 {public_id}。请把详情里的两段 GTM 代码贴进网站源代码（「查看网页源代码」能搜到），仅前端动态插入无效。"
      );
    }
    return format!(
      "首页未找到本站容器 {public_id}，但检测到其他 GTM：{}。请换成 Beacon 详情里的安装代码。",
      others
        .iter()
        .map(|s| s.as_str())
        .collect::<Vec<_>>()
        .join("、")
    );
  }

  // ID 出现了，但不是 Google 能认的完整安装
  match (scan.has_bootstrap_script, scan.has_noscript_iframe) {
    (false, true) => format!(
      "首页只有 {public_id} 的 noscript 片段，缺少 <head> 中的 GTM script。\
       Next.js 等框架若只在客户端/RSC 载荷里带脚本，Beacon 旧逻辑会误判通过，但 Google TAG_MANAGER 验证会失败。\
       请把详情里的 head 那段 script 写进服务端渲染的 HTML。{other_note}"
    ),
    (true, false) => format!(
      "首页有 {public_id} 的 script，但缺少 <body> 后的 noscript iframe。请补全详情里的第二段代码。{other_note}"
    ),
    _ => format!(
      "首页字符串里出现了 {public_id}，但未检测到可被 Google 识别的标准 GTM 安装片段\
       （常见于 Next.js 把代码序列化进 RSC，而不是真实 script/noscript 标签）。\
       请按详情将两段代码写入布局的原始 HTML。{other_note}"
    ),
  }
}

/// 抓取站点首页，检查是否具备标准 GTM 安装（script + noscript），供「等待部署」使用。
pub async fn check_homepage_gtm(
  settings: &Settings,
  domain: &str,
  public_id: &str,
) -> PageGtmCheck {
  let url = format!("https://{domain}/");
  let client = match GoogleClient::build_http(settings) {
    Ok(c) => c,
    Err(err) => {
      return PageGtmCheck {
        ok: false,
        message: format!("无法创建 HTTP 客户端：{err}"),
      };
    }
  };
  let res = match tokio::time::timeout(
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
  {
    Ok(Ok(res)) => res,
    Ok(Err(err)) => {
      return PageGtmCheck {
        ok: false,
        message: format!("无法访问 {url}：{err}"),
      };
    }
    Err(_) => {
      return PageGtmCheck {
        ok: false,
        message: format!("无法访问 {url}：请求超时"),
      };
    }
  };

  if !res.status().is_success() {
    return PageGtmCheck {
      ok: false,
      message: format!("首页返回 HTTP {}，请确认网站可以访问", res.status()),
    };
  }

  let html = match res.text().await {
    Ok(t) => t,
    Err(e) => {
      return PageGtmCheck {
        ok: false,
        message: format!("读取首页失败：{e}"),
      };
    }
  };

  let scan = scan_gtm_install(&html, public_id);
  // GSC 改用 META 后，不再要求 body 后零节点（Next.js 几乎总会插入 hidden）。
  let ok = scan.has_bootstrap_script && scan.has_noscript_iframe;
  PageGtmCheck {
    ok,
    message: describe_scan(public_id, &scan),
  }
}

pub async fn run_deploy_check_step(
  google: &GoogleClient,
  settings: &Settings,
  secrets: &Secrets,
  site: &Site,
) -> Result<StepResult, String> {
  let public_id = site
    .outputs
    .gtm_public_id
    .as_deref()
    .ok_or_else(|| "缺少 GTM ID，请先完成「创建 GTM 容器」".to_string())?;

  // 发布后立刻下发 META 令牌，与 GTM 代码一并展示给用户一次性部署。
  let (token, meta_outputs) = ensure_gsc_meta_token(google, settings, secrets, site).await?;
  let tag = meta_tag(&token);

  // 可选：向 Strapi 推送；失败不阻断，仍进入等待部署并展示手动代码。
  let (strapi_ok, strapi_msg) = if settings.strapi_enabled {
    let push = push_tracking_by_domain(
      settings,
      secrets,
      &site.domain,
      public_id,
      &token,
    )
    .await;
    (Some(push.ok), Some(push.message))
  } else {
    (None, None)
  };
  let strapi_line = match (settings.strapi_enabled, strapi_ok, strapi_msg.as_deref()) {
    (false, _, _) => None,
    (true, Some(true), Some(m)) => Some(format!("【Strapi】{m}")),
    (true, Some(false), Some(m)) => Some(format!(
      "【Strapi】{m}\n已回退为手动部署；下方代码请自行粘贴到网站。"
    )),
    (true, _, _) => {
      if strapi_configured(settings, secrets) {
        None
      } else {
        Some("【Strapi】已启用但未配置完整，已回退为手动部署。".into())
      }
    }
  };

  // 自动检查只安排一次：已安排/已执行过则不再重复计时
  let can_schedule_auto = matches!(strapi_ok, Some(true)) && !site.outputs.auto_check_done;
  let auto_hint = |scheduled: bool| -> Option<String> {
    if scheduled {
      Some(format!(
        "已安排 {STRAPI_AUTO_CHECK_DELAY_SECS} 秒后自动检查一次；若仍未通过，请自行点「检查部署与验证」。"
      ))
    } else if site.outputs.auto_check_done || matches!(strapi_ok, Some(true)) {
      Some("自动检查未检测到部署内容（或已用过一次自动检查）。请确认页面已生效后，自行点「检查部署与验证」。".into())
    } else {
      None
    }
  };

  let html = match fetch_homepage_html(settings, &site.domain).await {
    Ok(h) => h,
    Err(e) => {
      let outputs =
        with_strapi_outputs(meta_outputs, strapi_ok, strapi_msg.clone(), can_schedule_auto);
      let scheduled = can_schedule_auto;
      let mut parts = vec![e];
      if let Some(line) = strapi_line.clone() {
        parts.push(line);
      }
      if let Some(hint) = auto_hint(scheduled) {
        parts.push(hint);
      }
      parts.push(manual_install_reminder(public_id, &token));
      return Ok(StepResult {
        status: "waiting",
        message: parts.join("\n\n"),
        outputs,
      });
    }
  };
  let scan = scan_gtm_install(&html, public_id);
  let gtm_ok = scan.has_bootstrap_script && scan.has_noscript_iframe;
  let gtm_message = describe_scan(public_id, &scan);
  let meta_ok = html_has_verification_meta(&html, &token);

  if gtm_ok && meta_ok {
    let outputs = with_strapi_outputs(meta_outputs, strapi_ok, strapi_msg.clone(), false);
    let mut msg = format!(
      "{gtm_message}；同时已检测到 Search Console 验证 meta，将继续向 Google 提交验证。"
    );
    if let Some(line) = strapi_line {
      msg = format!("{line}\n\n{msg}");
    }
    return Ok(StepResult {
      status: "done",
      message: msg,
      outputs,
    });
  }

  let outputs =
    with_strapi_outputs(meta_outputs, strapi_ok, strapi_msg.clone(), can_schedule_auto);
  let scheduled = can_schedule_auto;
  let mut parts = Vec::new();
  if let Some(line) = strapi_line {
    parts.push(line);
  }
  if !gtm_ok {
    parts.push(format!("【GTM】{gtm_message}"));
  } else {
    parts.push(format!("【GTM】已通过（{public_id}）"));
  }
  if !meta_ok {
    let others = extract_verification_meta_contents(&html);
    if others.is_empty() {
      parts.push(format!(
        "【GSC META】首页原始 HTML 尚未包含验证 meta。请在 <head> 写入：\n{tag}"
      ));
    } else {
      parts.push(format!(
        "【GSC META】已有 google-site-verification，但 content 不是本账号令牌（现有：{}）。请改成：\n{tag}",
        others
          .iter()
          .map(|s| format!("「{s}」"))
          .collect::<Vec<_>>()
          .join("、")
      ));
    }
  } else {
    parts.push("【GSC META】已通过".into());
  }
  if let Some(hint) = auto_hint(scheduled) {
    parts.push(hint);
  }
  parts.push(manual_install_reminder(public_id, &token));

  Ok(StepResult {
    status: "waiting",
    message: parts.join("\n\n"),
    outputs,
  })
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn rejects_next_flight_only_install() {
    let html = r#"<!DOCTYPE html><html><head></head><body>
<div hidden></div>
<noscript><iframe src="https://www.googletagmanager.com/ns.html?id=GTM-MSGN2V6Q"></iframe></noscript>
<script>self.__next_f.push([1,"gtm.js?id='+i+dl;...','GTM-MSGN2V6Q');"])</script>
</body></html>"#;
    let scan = scan_gtm_install(html, "GTM-MSGN2V6Q");
    assert!(scan.has_noscript_iframe);
    assert!(!scan.has_bootstrap_script);
    assert!(!scan.body_gtm_immediate);
  }

  #[test]
  fn rejects_hidden_div_before_noscript() {
    let html = r#"<!DOCTYPE html><html><head>
<script>(function(w,d,s,l,i){j.src='https://www.googletagmanager.com/gtm.js?id='+i;
})(window,document,'script','dataLayer','GTM-ABC1234');</script>
</head><body><div hidden><!--$--><!--/$--></div>
<noscript><iframe src="https://www.googletagmanager.com/ns.html?id=GTM-ABC1234"></iframe></noscript>
</body></html>"#;
    let scan = scan_gtm_install(html, "GTM-ABC1234");
    assert!(scan.has_bootstrap_script);
    assert!(scan.has_noscript_iframe);
    assert!(!scan.body_gtm_immediate);
  }

  #[test]
  fn accepts_classic_install() {
    let html = r#"<!DOCTYPE html><html><head>
<script>(function(w,d,s,l,i){w[l]=w[l]||[];w[l].push({'gtm.start':new Date().getTime(),event:'gtm.js'});
var f=d.getElementsByTagName(s)[0],j=d.createElement(s),dl=l!='dataLayer'?'&l='+l:'';j.async=true;
j.src='https://www.googletagmanager.com/gtm.js?id='+i+dl;f.parentNode.insertBefore(j,f);
})(window,document,'script','dataLayer','GTM-ABC1234');</script>
</head><body>
<noscript><iframe src="https://www.googletagmanager.com/ns.html?id=GTM-ABC1234" height="0" width="0"
style="display:none;visibility:hidden"></iframe></noscript>
</body></html>"#;
    let scan = scan_gtm_install(html, "GTM-ABC1234");
    assert!(scan.has_bootstrap_script);
    assert!(scan.has_noscript_iframe);
    assert!(scan.body_gtm_immediate);
  }
}
