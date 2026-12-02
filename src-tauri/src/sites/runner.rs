use crate::commands::AppState;
use crate::sites::deploy::run_deploy_check_step;
use crate::sites::domain::{parse_new_site, NewSiteInput, ParseSiteError};
use crate::sites::ga::{run_data_stream_step, run_ga_property_step};
use crate::sites::gsc::{ensure_gsc_meta_token, run_gsc_add_step, run_gsc_verify_step};
use crate::sites::gtm::{run_gtm_container_step, StepResult};
use crate::sites::gtm_publish::run_gtm_publish_step;
use crate::sites::plan::{build_site_plan, SitePlan};
use crate::sites::store::{SiteDetail, SiteStore, STEP_KEYS};
use crate::sites::strapi::{outputs_after_push, push_tracking_by_domain};
use parking_lot::Mutex;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

/// 应用启动时：恢复仍挂着 auto_check_at 的等待部署任务。
pub fn resume_pending_auto_checks(state: Arc<AppState>) {
  let pending: Vec<(i64, String)> = {
    let store = state.sites.lock();
    match store.list() {
      Ok(sites) => sites
        .into_iter()
        .filter(|s| s.status == "waiting_deploy")
        .filter_map(|s| {
          s.outputs
            .auto_check_at
            .clone()
            .map(|due| (s.id, due))
        })
        .collect(),
      Err(_) => Vec::new(),
    }
  };
  for (site_id, due_at) in pending {
    schedule_auto_deploy_check(state.clone(), site_id, due_at);
  }
}

/// Strapi 成功写入后：到点仍处于等待部署则自动触发检查（可被手动检查抢先）。
fn schedule_auto_deploy_check(state: Arc<AppState>, site_id: i64, due_at: String) {
  tauri::async_runtime::spawn(async move {
    let sleep_for = chrono::DateTime::parse_from_rfc3339(&due_at)
      .ok()
      .map(|due| {
        let wait = due.with_timezone(&chrono::Utc) - chrono::Utc::now();
        wait.to_std().unwrap_or(Duration::ZERO)
      })
      .unwrap_or(Duration::from_secs(150));
    if !sleep_for.is_zero() {
      tokio::time::sleep(sleep_for).await;
    }

    {
      let store = state.sites.lock();
      let Ok(Some(site)) = store.get(site_id) else {
        return;
      };
      if site.status != "waiting_deploy" {
        return;
      }
      if site.outputs.auto_check_at.as_deref() != Some(due_at.as_str()) {
        return;
      }
      if state.runner.is_active(site_id) {
        return;
      }
      // 到点后清掉计划时间，避免 UI 继续倒计时 / 启动时重复恢复
      let mut cleared = site.outputs.clone();
      cleared.auto_check_at = None;
      let _ = store.update(site_id, None, None, None, Some(&cleared));
    }

    let _ = start_site(state, site_id);
  });
}

pub struct SiteRunner {
  active: Mutex<HashSet<i64>>,
}

impl SiteRunner {
  pub fn new() -> Self {
    Self {
      active: Mutex::new(HashSet::new()),
    }
  }

  pub fn is_active(&self, id: i64) -> bool {
    self.active.lock().contains(&id)
  }

  fn try_begin(&self, id: i64) -> bool {
    let mut guard = self.active.lock();
    if guard.contains(&id) {
      return false;
    }
    guard.insert(id);
    true
  }

  fn end(&self, id: i64) {
    self.active.lock().remove(&id);
  }
}

fn step_label(step: &str) -> String {
  match step {
    "gtm_container" => "创建 GTM 容器".into(),
    "deploy_check" => "部署与验证检测".into(),
    "ga_property" => "创建 GA4 属性".into(),
    "data_stream" => "创建数据流".into(),
    "gtm_publish" => "发布 GTM".into(),
    "gsc_verify" => "提交 GSC 验证".into(),
    "gsc_add" => "加入 GSC".into(),
    other => other.to_string(),
  }
}

fn fail_site(store: &SiteStore, site_id: i64, step: Option<&str>, message: &str) {
  if let Some(step) = step {
    let _ = store.set_step(site_id, step, "failed", message);
  }
  let _ = store.update(site_id, Some("failed"), None, Some(Some(message)), None);
}

async fn run_steps(state: Arc<AppState>, site_id: i64) {
  let (settings, secrets) = {
    let cfg = state.config.lock();
    (cfg.settings().clone(), cfg.secrets().clone())
  };

  let auth = state.google.check_auth(&settings, &secrets).await;
  if !auth.ok {
    let reasons: Vec<String> = auth
      .items
      .iter()
      .filter(|i| !i.ok)
      .map(|i| format!("{}：{}", i.label, i.message))
      .collect();
    let message = format!(
      "授权检查未通过，请处理后重新执行。{}",
      reasons.join("；")
    );
    fail_site(&state.sites.lock(), site_id, None, &message);
    return;
  }

  let start_step = {
    let store = state.sites.lock();
    match store.get(site_id) {
      Ok(Some(site)) => site.current_step.clone(),
      _ => return,
    }
  };

  let start_idx = STEP_KEYS
    .iter()
    .position(|s| *s == start_step.as_str())
    .unwrap_or(0);

  for step in &STEP_KEYS[start_idx..] {
    {
      let store = state.sites.lock();
      let _ = store.update(site_id, Some("running"), Some(step), Some(None), None);
      let _ = store.set_step(site_id, step, "running", "");
    }

    let site = {
      let store = state.sites.lock();
      match store.get(site_id) {
        Ok(Some(site)) => site,
        _ => return,
      }
    };

    let result: Result<StepResult, String> = match *step {
      "gtm_container" => {
        run_gtm_container_step(&state.google, &settings, &secrets, &site).await
      }
      "deploy_check" => {
        run_deploy_check_step(&state.google, &settings, &secrets, &site).await
      }
      "ga_property" => {
        run_ga_property_step(&state.google, &settings, &secrets, &site).await
      }
      "data_stream" => {
        run_data_stream_step(&state.google, &settings, &secrets, &site).await
      }
      "gtm_publish" => {
        run_gtm_publish_step(&state.google, &settings, &secrets, &site).await
      }
      "gsc_verify" => {
        let state_for_progress = state.clone();
        let step_owned = (*step).to_string();
        run_gsc_verify_step(
          &state.google,
          &settings,
          &secrets,
          &site,
          move |message| {
            let _ = state_for_progress.sites.lock().set_step(
              site_id,
              &step_owned,
              "running",
              message,
            );
          },
        )
        .await
      }
      "gsc_add" => run_gsc_add_step(&state.google, &settings, &secrets, &site).await,
      other => Err(format!(
        "「{}」尚未实现，将在后续开发阶段完成",
        step_label(other)
      )),
    };

    match result {
      Ok(result) if result.status == "waiting" => {
        let auto_check_at = {
          let store = state.sites.lock();
          let _ = store.set_step(site_id, step, "waiting", &result.message);
          // 必须合并 outputs（例如 GSC META 令牌），否则前端无法展示/复制
          let outputs = if let Ok(Some(current)) = store.get(site_id) {
            Some(SiteStore::merge_outputs(&current.outputs, &result.outputs))
          } else {
            None
          };
          let due = outputs
            .as_ref()
            .and_then(|o| o.auto_check_at.clone());
          let _ = store.update(
            site_id,
            Some("waiting_deploy"),
            Some(step),
            Some(None),
            outputs.as_ref(),
          );
          due
        };
        if let Some(due) = auto_check_at {
          schedule_auto_deploy_check(state.clone(), site_id, due);
        }
        return;
      }
      Ok(result) => {
        let store = state.sites.lock();
        let _ = store.set_step(site_id, step, "done", &result.message);
        if let Ok(Some(current)) = store.get(site_id) {
          let mut merged = SiteStore::merge_outputs(&current.outputs, &result.outputs);
          if *step == "deploy_check" {
            merged.auto_check_at = None;
          }
          let _ = store.update(site_id, None, None, None, Some(&merged));
        }
      }
      Err(err) => {
        fail_site(&state.sites.lock(), site_id, Some(step), &err);
        return;
      }
    }
  }

  let _ = state
    .sites
    .lock()
    .update(site_id, Some("done"), None, Some(None), None);
}

pub fn start_site(state: Arc<AppState>, site_id: i64) -> bool {
  if !state.runner.try_begin(site_id) {
    return false;
  }
  {
    let store = state.sites.lock();
    let _ = store.update(site_id, Some("running"), None, Some(None), None);
  }
  tauri::async_runtime::spawn(async move {
    run_steps(state.clone(), site_id).await;
    state.runner.end(site_id);
  });
  true
}

pub fn create_and_start(
  state: Arc<AppState>,
  input: NewSiteInput,
) -> Result<SiteDetail, String> {
  let parsed = {
    let store = state.sites.lock();
    parse_new_site(&input, |d| store.domain_exists(d)).map_err(|e| match e {
      ParseSiteError::Invalid { .. } => e.to_json(),
    })?
  };
  let site = {
    let store = state.sites.lock();
    store.insert(
      &parsed.domain,
      &parsed.name,
      &parsed.sitemap_url,
      parsed.track_click,
      parsed.track_outbound,
      parsed.track_form,
    )?
  };
  start_site(state.clone(), site.id);
  state
    .sites
    .lock()
    .get_detail(site.id)?
    .ok_or_else(|| "创建后读取站点失败".into())
}

pub fn check_deploy(state: Arc<AppState>, site_id: i64) -> Result<SiteDetail, String> {
  {
    let store = state.sites.lock();
    let site = store
      .get(site_id)?
      .ok_or_else(|| "站点不存在".to_string())?;
    if site.status != "waiting_deploy" || state.runner.is_active(site_id) {
      return Err("站点当前不在等待部署状态".into());
    }
  }
  start_site(state.clone(), site_id);
  state
    .sites
    .lock()
    .get_detail(site_id)?
    .ok_or_else(|| "站点不存在".into())
}

/// 仅重试「调用接口自动填写」，不跑完整部署检查。成功则重新安排 150s 自动检查。
pub async fn retry_strapi_push(
  state: Arc<AppState>,
  site_id: i64,
) -> Result<SiteDetail, String> {
  if state.runner.is_active(site_id) {
    return Err("站点正在执行中，请稍后再试".into());
  }
  let site = {
    let store = state.sites.lock();
    store
      .get(site_id)?
      .ok_or_else(|| "站点不存在".to_string())?
  };
  let public_id = site
    .outputs
    .gtm_public_id
    .clone()
    .filter(|s| !s.trim().is_empty())
    .ok_or_else(|| "缺少 GTM ID，请先完成「创建 GTM 容器」".to_string())?;

  if !state.runner.try_begin(site_id) {
    return Err("站点正在执行中，请稍后再试".into());
  }

  let (settings, secrets) = {
    let cfg = state.config.lock();
    (cfg.settings().clone(), cfg.secrets().clone())
  };

  let (push, patch, schedule) =
    match ensure_gsc_meta_token(&state.google, &settings, &secrets, &site).await {
      Ok((token, meta_outputs)) => {
        let push =
          push_tracking_by_domain(&settings, &secrets, &site.domain, &public_id, &token).await;
        // 自动检查只安排一次
        let schedule = push.ok
          && site.status == "waiting_deploy"
          && !site.outputs.auto_check_done;
        let mut patch = outputs_after_push(&push, schedule);
        patch.gsc_meta_token = meta_outputs.gsc_meta_token;
        (push, patch, schedule)
      }
      Err(e) => {
        let push = crate::sites::strapi::StrapiPushResult {
          ok: false,
          message: format!("获取 META 令牌失败，无法写入：{e}"),
        };
        (push.clone(), outputs_after_push(&push, false), false)
      }
    };

  let due = {
    let store = state.sites.lock();
    let merged = if let Ok(Some(current)) = store.get(site_id) {
      SiteStore::merge_outputs(&current.outputs, &patch)
    } else {
      patch.clone()
    };
    let due = merged.auto_check_at.clone();
    let _ = store.update(site_id, None, None, None, Some(&merged));
    if site.current_step == "deploy_check" && site.status == "waiting_deploy" {
      let _ = store.set_step(site_id, "deploy_check", "waiting", &push.message);
    }
    due
  };

  if schedule {
    if let Some(due) = due {
      schedule_auto_deploy_check(state.clone(), site_id, due);
    }
  }
  state.runner.end(site_id);

  state
    .sites
    .lock()
    .get_detail(site_id)?
    .ok_or_else(|| "站点不存在".into())
}

pub fn delete_site(state: Arc<AppState>, site_id: i64) -> Result<(), String> {
  if state.runner.is_active(site_id) {
    return Err("站点正在执行中，请稍后再删除".into());
  }
  state.sites.lock().delete(site_id)
}

pub fn resume_site(state: Arc<AppState>, site_id: i64) -> Result<SiteDetail, String> {
  {
    let store = state.sites.lock();
    let site = store
      .get(site_id)?
      .ok_or_else(|| "站点不存在".to_string())?;
    if site.status != "failed" || state.runner.is_active(site_id) {
      return Err("只有失败的任务可以从失败处继续".into());
    }
  }
  start_site(state.clone(), site_id);
  state
    .sites
    .lock()
    .get_detail(site_id)?
    .ok_or_else(|| "站点不存在".into())
}

pub fn preview_site(state: &AppState, input: NewSiteInput) -> Result<SitePlan, String> {
  let parsed = parse_new_site(&input, |_| Ok(false)).map_err(|e| match e {
    ParseSiteError::Invalid { .. } => e.to_json(),
  })?;
  let cfg = state.config.lock();
  Ok(build_site_plan(
    &parsed,
    cfg.settings(),
    &cfg.credential_status(),
  ))
}
