<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue'
import type { NewSiteErrors, SiteDetail, SitePlan } from '../../shared/sites'
import { gtmSnippets } from '../../shared/sites'
import {
  ApiError,
  checkDeploy,
  createSite,
  errorMessage,
  fetchSite,
  previewSite,
  retryStrapiPush,
} from '@/api'
import PlanPreview from './PlanPreview.vue'

const emit = defineEmits<{
  close: []
  done: [site: SiteDetail]
}>()

const STEPS = [
  { key: 1, label: '网站信息' },
  { key: 2, label: '安装代码' },
  { key: 3, label: '验证接入' },
] as const

const step = ref(1)
const domain = ref('')
const name = ref('')
const sitemapUrl = ref('')
const trackClick = ref(true)
const trackOutbound = ref(true)
const trackForm = ref(true)
const errors = ref<NewSiteErrors>({})
const submitError = ref('')
const pending = ref<'create' | 'preview' | 'check' | 'strapi' | null>(null)
const plan = ref<SitePlan | null>(null)
const site = ref<SiteDetail | null>(null)
const copied = ref<string | null>(null)
let pollTimer: ReturnType<typeof setTimeout> | undefined
let copyTimer: ReturnType<typeof setTimeout> | undefined

const sitemapPlaceholder = computed(() => {
  const host = domain.value
    .trim()
    .replace(/^https?:\/\//i, '')
    .replace(/\/+$/, '')
  return `默认 https://${host || '{域名}'}/sitemap.xml`
})

const snippets = computed(() =>
  site.value?.outputs.gtmPublicId ? gtmSnippets(site.value.outputs.gtmPublicId) : null,
)

function normalizeGscMetaToken(raw: string): string {
  const t = raw.trim()
  if (!t) return ''
  if (!t.includes('<')) return t
  const re = /\bcontent\s*=\s*["']([^"'<>]+)["']/gi
  let last = ''
  let m: RegExpExecArray | null
  while ((m = re.exec(t))) {
    const v = m[1]?.trim()
    if (v) last = v
  }
  return last || t
}

const gscMetaContent = computed(() => {
  const raw = site.value?.outputs.gscMetaToken
  if (!raw) return null
  return normalizeGscMetaToken(raw) || null
})

const waitingDeploy = computed(() => site.value?.status === 'waiting_deploy')
const autoCheckAt = computed(() => site.value?.outputs.autoCheckAt)
const autoCheckRemainSec = ref<number | null>(null)
let countdownTimer: ReturnType<typeof setInterval> | undefined

function refreshAutoCheckCountdown() {
  const raw = autoCheckAt.value
  if (!raw || site.value?.status !== 'waiting_deploy') {
    autoCheckRemainSec.value = null
    return
  }
  const due = Date.parse(raw)
  if (Number.isNaN(due)) {
    autoCheckRemainSec.value = null
    return
  }
  autoCheckRemainSec.value = Math.max(0, Math.ceil((due - Date.now()) / 1000))
}

const autoCheckCountdownLabel = computed(() => {
  const sec = autoCheckRemainSec.value
  if (sec === null) return null
  if (sec <= 0) return '即将自动检查…'
  const m = Math.floor(sec / 60)
  const s = sec % 60
  return m > 0 ? `${m} 分 ${s} 秒后自动检查` : `${s} 秒后自动检查`
})

watch(
  [autoCheckAt, waitingDeploy],
  () => {
    clearInterval(countdownTimer)
    refreshAutoCheckCountdown()
    if (autoCheckAt.value && waitingDeploy.value) {
      countdownTimer = setInterval(refreshAutoCheckCountdown, 1000)
    }
  },
  { immediate: true },
)

/** GTM 片段与 META 令牌都就绪后，才视为「一次性安装代码」可展示。 */
const step2Ready = computed(() => Boolean(snippets.value && gscMetaContent.value))

async function refreshSite() {
  if (!site.value) return
  try {
    site.value = await fetchSite(site.value.id)
  } catch {
    /* keep last */
  }
  const needCodes = !snippets.value || !gscMetaContent.value
  const autoPending = site.value.status === 'waiting_deploy' && Boolean(site.value.outputs.autoCheckAt)
  if (
    site.value.status === 'running' ||
    autoPending ||
    (needCodes && site.value.status !== 'failed')
  ) {
    pollTimer = setTimeout(refreshSite, 2000)
  }
}

watch(step, (s) => {
  clearTimeout(pollTimer)
  if (s >= 2 && site.value) void refreshSite()
})

onBeforeUnmount(() => {
  clearTimeout(pollTimer)
  clearTimeout(copyTimer)
  clearInterval(countdownTimer)
})

async function run(action: 'create' | 'preview') {
  pending.value = action
  errors.value = {}
  submitError.value = ''
  const input = {
    domain: domain.value,
    name: name.value,
    sitemapUrl: sitemapUrl.value || undefined,
    trackClick: trackClick.value,
    trackOutbound: trackOutbound.value,
    trackForm: trackForm.value,
  }
  try {
    if (action === 'preview') {
      plan.value = await previewSite(input)
      return
    }
    site.value = await createSite(input)
    plan.value = null
    step.value = 2
    emit('done', site.value)
    void refreshSite()
  } catch (err) {
    const body = err instanceof ApiError ? (err.body as { errors?: NewSiteErrors } | null) : null
    if (body?.errors) errors.value = body.errors
    else submitError.value = `${action === 'preview' ? '预演' : '创建'}失败：${errorMessage(err)}`
  } finally {
    pending.value = null
  }
}

async function copy(text: string, key: string) {
  await navigator.clipboard.writeText(text)
  copied.value = key
  clearTimeout(copyTimer)
  copyTimer = setTimeout(() => {
    copied.value = null
  }, 1500)
}

async function runCheck() {
  if (!site.value) return
  pending.value = 'check'
  submitError.value = ''
  try {
    site.value = await checkDeploy(site.value.id)
    emit('done', site.value)
    if (site.value.status === 'waiting_deploy') {
      step.value = 3
    }
  } catch (err) {
    submitError.value = `检查失败：${errorMessage(err)}`
  } finally {
    pending.value = null
  }
}

async function runRetryStrapi() {
  if (!site.value) return
  pending.value = 'strapi'
  submitError.value = ''
  try {
    site.value = await retryStrapiPush(site.value.id)
    emit('done', site.value)
  } catch (err) {
    submitError.value = `重新自动写入失败：${errorMessage(err)}`
  } finally {
    pending.value = null
  }
}

function finish() {
  if (site.value) emit('done', site.value)
  emit('close')
}
</script>

<template>
  <div class="wizard">
    <header class="wizard-top">
      <div>
        <h2 class="wizard-title">添加网站</h2>
        <p class="text-muted wizard-sub">三步完成创建、安装与验证。</p>
      </div>
      <button type="button" class="btn" @click="finish">{{ site ? '返回列表' : '取消' }}</button>
    </header>

    <ol class="stepper" aria-label="接入步骤">
      <li
        v-for="item in STEPS"
        :key="item.key"
        class="stepper-item"
        :class="{ active: step === item.key, done: step > item.key }"
      >
        <span class="stepper-index">{{ item.key }}</span>
        <span class="stepper-label">{{ item.label }}</span>
      </li>
    </ol>

    <div class="wizard-grid">
      <section class="card main-card">
        <!-- Step 1 -->
        <template v-if="step === 1">
          <header class="card-header">
            <div>
              <h3 class="card-title">接入一个新网站</h3>
              <p class="card-subtitle">填写基本信息后创建，随后安装 GTM 并验证 Search Console。</p>
            </div>
          </header>
          <form class="card-body form" @submit.prevent="run('create')">
            <div class="fields">
              <label class="field">
                <span class="field-label">网站名称<span class="required">*</span></span>
                <input
                  v-model="name"
                  class="input"
                  :class="{ invalid: errors.name }"
                  placeholder="显示在列表中，同时用作 GTM / GA4 名称"
                />
                <span v-if="errors.name" class="field-error">{{ errors.name }}</span>
                <span v-else class="field-hint">显示在侧栏和管理列表中。</span>
              </label>
              <label class="field">
                <span class="field-label">域名<span class="required">*</span></span>
                <input
                  v-model="domain"
                  class="input"
                  :class="{ invalid: errors.domain }"
                  placeholder="example.com"
                  autocomplete="off"
                />
                <span v-if="errors.domain" class="field-error">{{ errors.domain }}</span>
                <span v-else class="field-hint">输入域名，如 example.com，无需 https://。</span>
              </label>
              <label class="field">
                <span class="field-label">sitemap（选填）</span>
                <input
                  v-model="sitemapUrl"
                  class="input"
                  :class="{ invalid: errors.sitemapUrl }"
                  :placeholder="sitemapPlaceholder"
                />
                <span v-if="errors.sitemapUrl" class="field-error">{{ errors.sitemapUrl }}</span>
              </label>
            </div>

            <div class="tracking">
              <div class="tracking-head">
                <span class="field-label">要自动监听什么？</span>
                <span class="text-muted tracking-hint">默认全开；会写入 GTM 并发送到 GA4</span>
              </div>
              <div class="choice-grid">
                <label class="choice" :class="{ 'choice-on': trackClick }">
                  <span class="choice-top">
                    <span class="choice-title">点击</span>
                    <input v-model="trackClick" type="checkbox" />
                  </span>
                  <span class="choice-desc">所有元素点击 → <code>click</code></span>
                </label>
                <label class="choice" :class="{ 'choice-on': trackOutbound }">
                  <span class="choice-top">
                    <span class="choice-title">出站链接</span>
                    <input v-model="trackOutbound" type="checkbox" />
                  </span>
                  <span class="choice-desc">点到外站 → <code>apk_download</code></span>
                </label>
                <label class="choice" :class="{ 'choice-on': trackForm }">
                  <span class="choice-top">
                    <span class="choice-title">表单提交</span>
                    <input v-model="trackForm" type="checkbox" />
                  </span>
                  <span class="choice-desc">提交表单 → <code>form_submit</code></span>
                </label>
              </div>
            </div>

            <div class="info-banner">
              创建后将自动开通 GTM / GA4；下一步会一次性给出 GTM 安装代码与 Search Console
              META，部署后只需检查一次。
            </div>

            <div class="form-actions">
              <button type="submit" class="btn btn-primary" :disabled="pending !== null">
                <span v-if="pending === 'create'" class="spinner"></span>
                创建并继续
              </button>
              <button type="button" class="btn" :disabled="pending !== null" @click="run('preview')">
                <span v-if="pending === 'preview'" class="spinner"></span>
                先预演
              </button>
              <button type="button" class="btn btn-ghost" @click="emit('close')">取消</button>
            </div>
            <div v-if="submitError" class="alert alert-danger">{{ submitError }}</div>
            <PlanPreview v-if="plan" :plan="plan" @close="plan = null" />
          </form>
        </template>

        <!-- Step 2：一次性给出 GTM + META -->
        <template v-else-if="step === 2">
          <header class="card-header">
            <div>
              <h3 class="card-title">一次性安装代码</h3>
              <p class="card-subtitle">
                同时部署 GTM（head + body）与 Search Console META。须出现在「查看网页源代码」。
              </p>
            </div>
          </header>
          <div class="card-body stack">
            <div v-if="!step2Ready" class="waiting">
              <span class="spinner"></span>
              <div>
                <p class="waiting-title">正在准备 GTM 与 META 令牌…</p>
                <p class="text-muted">
                  {{
                    site?.error ||
                    site?.steps.find((s) => s.status === 'running' || s.status === 'waiting')
                      ?.message ||
                    '请稍候，全部安装代码就绪后会显示在这里。'
                  }}
                </p>
              </div>
            </div>
            <template v-else>
              <div
                v-if="site?.outputs.strapiPushMessage"
                class="alert"
                :class="site.outputs.strapiPushOk ? 'alert-success' : 'alert-danger'"
              >
                <span class="alert-title">{{
                  site.outputs.strapiPushOk ? '自动填写已写入' : '自动填写写入未成功'
                }}</span>
                <pre class="strapi-diag selectable">{{ site.outputs.strapiPushMessage }}</pre>
                <span v-if="site.outputs.strapiPushOk && autoCheckCountdownLabel" class="text-muted">
                  {{ autoCheckCountdownLabel }}；仅自动检查一次，未通过请自行点检查。
                </span>
                <span
                  v-else-if="site.outputs.strapiPushOk && site.outputs.autoCheckDone"
                  class="text-muted"
                >
                  自动检查已执行过。未通过请自行点「检查部署与验证」。
                </span>
                <div v-if="!site.outputs.strapiPushOk" class="form-actions">
                  <button
                    type="button"
                    class="btn btn-primary btn-sm"
                    :disabled="pending !== null"
                    @click="runRetryStrapi"
                  >
                    <span v-if="pending === 'strapi'" class="spinner"></span>
                    重新自动写入
                  </button>
                </div>
              </div>
              <p class="text-muted">
                容器
                <strong class="mono accent">{{ site?.outputs.gtmPublicId }}</strong>
                · 无论自动写入是否成功，请保留下方手动粘贴内容
              </p>
              <div class="snippets">
                <div class="snippet">
                  <div class="snippet-bar">
                    <span>GTM · 放到 <code>&lt;head&gt;</code> 尽量靠前</span>
                    <button
                      type="button"
                      class="btn btn-sm"
                      @click="copy(snippets!.head, 'head')"
                    >
                      {{ copied === 'head' ? '已复制' : '复制' }}
                    </button>
                  </div>
                  <pre class="selectable">{{ snippets!.head }}</pre>
                </div>
                <div class="snippet">
                  <div class="snippet-bar">
                    <span>GTM · 放到 <code>&lt;body&gt;</code> 开始标签后</span>
                    <button
                      type="button"
                      class="btn btn-sm"
                      @click="copy(snippets!.body, 'body')"
                    >
                      {{ copied === 'body' ? '已复制' : '复制' }}
                    </button>
                  </div>
                  <pre class="selectable">{{ snippets!.body }}</pre>
                </div>
              </div>
              <button type="button" class="tile" @click="copy(gscMetaContent!, 'meta')">
                <span class="tile-label">GSC 验证 content（写入 meta 的 content）</span>
                <span class="tile-value mono">{{ gscMetaContent }}</span>
                <span class="tile-copy">{{ copied === 'meta' ? '已复制' : '复制' }}</span>
              </button>
              <p class="text-muted">
                META 示例：
                <code
                  >&lt;meta name="google-site-verification" content="{{ gscMetaContent }}" /&gt;</code
                >
              </p>
            </template>
            <div class="form-actions">
              <button
                type="button"
                class="btn btn-primary"
                :disabled="!step2Ready"
                @click="step = 3"
              >
                已全部部署，去验证
              </button>
              <button type="button" class="btn" @click="finish">稍后再说</button>
            </div>
          </div>
        </template>

        <!-- Step 3：一次检查 -->
        <template v-else>
          <header class="card-header">
            <div>
              <h3 class="card-title">验证接入</h3>
              <p class="card-subtitle">
                一次检查同时确认 GTM 安装与 Search Console META，通过后自动提交验证。
              </p>
            </div>
          </header>
          <div class="card-body stack">
            <div v-if="site?.status === 'done'" class="alert alert-success">
              <span class="alert-title">接入完成</span>
              <span>GTM、GA4、Search Console 已打通。</span>
            </div>
            <div v-else-if="waitingDeploy" class="alert alert-warning">
              <span class="alert-title">等待部署检测</span>
              <span>
                请确认 GTM 两段代码与 META（content=
                <strong class="mono">{{ gscMetaContent }}</strong>
                ）均已写入原始 HTML，然后可手动点「检查部署与验证」。
              </span>
              <span v-if="autoCheckCountdownLabel" class="text-muted">
                {{ autoCheckCountdownLabel }}（也可提前手动检查）
              </span>
            </div>
            <div v-else class="alert alert-info">
              <span class="alert-title">当前状态：{{ site?.status }}</span>
              <span>
                {{
                  site?.error ||
                  site?.steps.find((s) => s.step === site?.currentStep)?.message ||
                  '任务仍在执行，可稍后检查。'
                }}
              </span>
            </div>

            <div v-if="submitError" class="alert alert-danger">{{ submitError }}</div>

            <div class="form-actions">
              <button
                v-if="site?.status !== 'done'"
                type="button"
                class="btn btn-primary"
                :disabled="pending !== null || site?.status === 'running'"
                @click="runCheck"
              >
                <span v-if="pending === 'check'" class="spinner"></span>
                检查部署与验证
              </button>
              <button type="button" class="btn" @click="finish">完成并返回</button>
              <button type="button" class="btn btn-ghost" @click="step = 2">上一步</button>
            </div>
          </div>
        </template>
      </section>

      <aside class="card side-card">
        <header class="card-header">
          <div>
            <h3 class="card-title">接入说明</h3>
            <p class="card-subtitle">GTM 与 META 一次部署、一次检查。</p>
          </div>
        </header>
        <div class="card-body">
          <ul class="tips">
            <li>域名与名称创建后不可在此向导中修改；失败可在列表中继续。</li>
            <li>GTM 与 META 须一并写入服务端 HTML；Next.js 请写在 layout。</li>
            <li>验证以「查看网页源代码」为准，客户端动态插入无效。</li>
            <li>META 的 content 只需令牌字符串；可手动检查，Strapi 成功时约 150 秒后也会自动检查。</li>
          </ul>
        </div>
      </aside>
    </div>
  </div>
</template>

<style scoped>
.wizard {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  gap: 16px;
  overflow: auto;
}

.wizard-top {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 12px;
}

.wizard-title {
  font-size: 22px;
  font-weight: 700;
  letter-spacing: -0.02em;
}

.wizard-sub {
  margin-top: 4px;
  font-size: 13px;
}

.stepper {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-wrap: wrap;
  gap: 8px 20px;
}

.stepper-item {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  color: var(--text-subtle);
  font-size: 13px;
  font-weight: 500;
}

.stepper-item.active {
  color: var(--accent);
}

.stepper-item.done {
  color: var(--text);
}

.stepper-index {
  display: grid;
  place-items: center;
  width: 22px;
  height: 22px;
  border-radius: 999px;
  border: 1px solid var(--border-strong);
  font-size: 12px;
  font-weight: 600;
}

.stepper-item.active .stepper-index {
  border-color: var(--accent);
  background: var(--accent);
  color: #fff;
}

.stepper-item.done .stepper-index {
  border-color: var(--accent-border);
  background: var(--accent-soft);
  color: var(--accent);
}

.wizard-grid {
  display: grid;
  grid-template-columns: minmax(0, 1.6fr) minmax(240px, 0.8fr);
  gap: 14px;
  align-items: start;
}

.main-card,
.side-card {
  min-width: 0;
}

.form,
.stack {
  display: grid;
  gap: 14px;
}

.fields {
  display: grid;
  gap: 14px;
}

.tracking {
  display: grid;
  gap: 8px;
}

.tracking-head {
  display: flex;
  flex-wrap: wrap;
  gap: 6px 10px;
  align-items: baseline;
}

.tracking-hint {
  font-size: 12px;
}

.info-banner {
  padding: 12px 14px;
  border-radius: var(--radius-sm);
  background: var(--accent-soft);
  border: 1px solid var(--accent-border);
  color: #0043ce;
  font-size: 12.5px;
  line-height: 1.45;
}

.form-actions {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  align-items: center;
}

.tips {
  margin: 0;
  padding-left: 18px;
  display: grid;
  gap: 10px;
  color: var(--text-muted);
  font-size: 12.5px;
  line-height: 1.45;
}

.waiting {
  display: flex;
  gap: 12px;
  align-items: flex-start;
  padding: 16px;
  border: 1px dashed var(--border-strong);
  border-radius: var(--radius-sm);
  background: var(--surface-muted);
}

.waiting-title {
  font-weight: 600;
  margin-bottom: 2px;
}

.snippets {
  display: grid;
  gap: 10px;
}

.snippet {
  border: 1px solid var(--border);
  border-radius: var(--radius-sm);
  overflow: hidden;
}

.snippet-bar {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 8px 12px;
  background: var(--surface-muted);
  border-bottom: 1px solid var(--border);
  font-size: 12.5px;
}

.snippet-bar .btn {
  margin-left: auto;
}

pre {
  margin: 0;
  padding: 10px 12px;
  max-height: 160px;
  background: #111827;
  color: #e5e7eb;
  font-family: var(--font-mono);
  font-size: 11px;
  line-height: 1.45;
  overflow: auto;
  user-select: text;
}

.accent {
  color: var(--accent);
}

.tile {
  position: relative;
  display: grid;
  gap: 4px;
  padding: 12px 14px;
  border: 1px solid var(--border);
  border-radius: var(--radius-sm);
  background: var(--surface);
  text-align: left;
  cursor: pointer;
  font: inherit;
  color: inherit;
}

.tile:hover {
  border-color: var(--accent-border);
  background: var(--accent-soft);
}

.tile-label {
  font-size: 12px;
  color: var(--text-muted);
}

.tile-value {
  font-size: 14px;
  font-weight: 600;
  color: var(--accent);
  word-break: break-all;
}

.tile-copy {
  position: absolute;
  top: 12px;
  right: 14px;
  font-size: 11px;
  color: var(--accent);
}

@media (max-width: 960px) {
  .wizard-grid {
    grid-template-columns: 1fr;
  }
}
</style>
