<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import type { Site, SiteDetail } from '../../shared/sites'
import { errorMessage, fetchSites, getRuntimeInfo } from '@/api'
import AddSiteWizard from './AddSiteWizard.vue'
import SiteDetailPanel from './SiteDetailPanel.vue'
import SiteList from './SiteList.vue'

const POLL_INTERVAL_MS = 3000

const sites = ref<Site[]>([])
const selectedId = ref<number | null>(null)
const loadError = ref('')
const loaded = ref(false)
const sitesReady = ref(true)
const showWizard = ref(false)
let pollTimer: ReturnType<typeof setTimeout> | undefined

const metrics = computed(() => {
  const all = sites.value
  return [
    {
      label: '全部网站',
      value: String(all.length),
      hint: loaded.value ? '本机任务总数' : '加载中…',
    },
    {
      label: '进行中',
      value: String(all.filter((s) => s.status === 'running').length),
      hint: '正在调用 Google API',
    },
    {
      label: '等待操作',
      value: String(all.filter((s) => s.status === 'waiting_deploy').length),
      hint: '待一次性部署 GTM + META',
    },
    {
      label: '已完成',
      value: String(all.filter((s) => s.status === 'done').length),
      hint: 'GTM · GA4 · GSC 已打通',
    },
  ]
})

async function loadSites() {
  clearTimeout(pollTimer)
  try {
    const runtime = await getRuntimeInfo()
    sitesReady.value = runtime.sitesReady
    if (!runtime.sitesReady) {
      sites.value = []
      loadError.value = ''
      loaded.value = true
      return
    }
    sites.value = await fetchSites()
    loadError.value = ''
    if (selectedId.value === null && sites.value[0]) selectedId.value = sites.value[0].id
  } catch (err) {
    loadError.value = `加载网站失败：${errorMessage(err)}`
  }
  loaded.value = true
  if (!showWizard.value && sites.value.some((site) => site.status === 'running')) {
    pollTimer = setTimeout(loadSites, POLL_INTERVAL_MS)
  }
}

function onWizardDone(site: SiteDetail) {
  selectedId.value = site.id
  void loadSites()
}

function closeWizard() {
  showWizard.value = false
  void loadSites()
}

async function onDeleted() {
  selectedId.value = null
  await loadSites()
  if (sites.value[0]) selectedId.value = sites.value[0].id
}

onMounted(loadSites)
onBeforeUnmount(() => clearTimeout(pollTimer))
</script>

<template>
  <div class="sites-view">
    <div v-if="!sitesReady" class="panel notice-panel">
      <div class="panel-body notice">
        <h2 class="panel-title">网站功能未就绪</h2>
        <p class="text-muted">当前运行环境未启用网站自动化，请使用桌面端打开。</p>
      </div>
    </div>
    <AddSiteWizard
      v-else-if="showWizard"
      @close="closeWizard"
      @done="onWizardDone"
    />
    <template v-else>
      <header class="page-header">
        <div>
          <h1 class="page-title">网站管理</h1>
          <p class="page-desc">添加网站，自动开通并跟踪 GTM / GA4 / Search Console</p>
        </div>
        <button type="button" class="btn btn-primary" @click="showWizard = true">添加网站</button>
      </header>

      <section class="metrics" aria-label="网站概览">
        <article v-for="m in metrics" :key="m.label" class="metric-card">
          <div class="metric-label">{{ m.label }}</div>
          <div class="metric-value">{{ m.value }}</div>
          <div class="metric-hint">{{ m.hint }}</div>
        </article>
      </section>

      <div v-if="loadError" class="alert alert-danger">{{ loadError }}</div>

      <div class="master-detail">
        <div class="list-pane">
          <SiteList
            :sites="sites"
            :selected-id="selectedId"
            :loaded="loaded"
            @select="selectedId = $event"
            @add="showWizard = true"
          />
        </div>
        <div class="detail-pane">
          <SiteDetailPanel
            v-if="selectedId !== null"
            :site-id="selectedId"
            @changed="loadSites"
            @deleted="onDeleted"
          />
          <div v-else class="card empty-detail">
            <p class="empty-title">选择左侧网站</p>
            <p class="text-muted">
              安装代码、产出 ID 与健康检查都会显示在这里；也可点「添加网站」开始接入。
            </p>
            <button type="button" class="btn btn-primary empty-cta" @click="showWizard = true">
              添加网站
            </button>
          </div>
        </div>
      </div>
    </template>
  </div>
</template>

<style scoped>
.sites-view {
  flex: 1 1 0;
  min-height: 0;
  height: 100%;
  display: flex;
  flex-direction: column;
  gap: 14px;
  overflow: hidden;
}

.page-header {
  flex: none;
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 16px;
}

.page-title {
  font-size: 22px;
  font-weight: 700;
  letter-spacing: -0.02em;
  line-height: 1.2;
}

.page-desc {
  margin-top: 4px;
  font-size: 13px;
  color: var(--text-muted);
  line-height: 1.4;
}

.notice-panel {
  max-width: 560px;
}

.notice {
  display: grid;
  gap: 8px;
  padding: 28px 8px 20px;
}

.metrics {
  flex: none;
  display: grid;
  grid-template-columns: repeat(4, minmax(0, 1fr));
  gap: 12px;
}

.metric-card {
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: var(--radius);
  padding: 14px 16px 12px;
  min-width: 0;
}

.metric-label {
  font-size: 12.5px;
  color: var(--text-muted);
  font-weight: 500;
}

.metric-value {
  margin-top: 6px;
  font-size: 28px;
  font-weight: 700;
  letter-spacing: -0.03em;
  line-height: 1.1;
  color: var(--accent);
}

.metric-hint {
  margin-top: 6px;
  font-size: 12px;
  color: var(--text-subtle);
  line-height: 1.35;
}

.master-detail {
  flex: 1 1 0;
  min-height: 0;
  display: grid;
  grid-template-columns: minmax(280px, 340px) minmax(0, 1fr);
  grid-template-rows: minmax(0, 1fr);
  gap: 14px;
  overflow: hidden;
}

.list-pane,
.detail-pane {
  position: relative;
  min-width: 0;
  min-height: 0;
  overflow: hidden;
}

.list-pane > :deep(.list-card),
.detail-pane > :deep(.detail),
.detail-pane > .empty-detail {
  position: absolute;
  inset: 0;
  width: auto;
  height: auto;
  max-height: none;
}

.empty-detail {
  display: grid;
  place-content: center;
  gap: 8px;
  padding: 28px 24px;
  text-align: center;
  overflow: auto;
  color: var(--text-muted);
  background: var(--surface);
}

.empty-title {
  font-weight: 600;
  color: var(--text);
  letter-spacing: -0.01em;
}

.empty-cta {
  justify-self: center;
  margin-top: 6px;
}

@media (max-width: 1100px) {
  .metrics {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
}

@media (max-width: 900px) {
  .master-detail {
    grid-template-columns: 1fr;
    grid-template-rows: minmax(160px, 34vh) minmax(0, 1fr);
  }
}

@media (max-height: 760px) {
  .metrics {
    display: none;
  }

  .sites-view {
    gap: 10px;
  }
}
</style>
