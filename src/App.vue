<script setup lang="ts">
import { computed, ref } from 'vue'
import AuthCheckPanel from '@/components/AuthCheckPanel.vue'
import SettingsPanel from '@/components/SettingsPanel.vue'
import SitesView from '@/components/SitesView.vue'
import { getRuntimeInfo } from '@/api'

const tab = ref<'sites' | 'settings' | 'auth'>('sites')
getRuntimeInfo()
  .then((info) => {
    if (!info.sitesReady) tab.value = 'settings'
  })
  .catch(() => {})

const navGroups = [
  {
    title: '工作台',
    items: [{ key: 'sites' as const, label: '网站管理', hint: 'GTM · GA4 · GSC' }],
  },
  {
    title: '系统',
    items: [
      { key: 'settings' as const, label: '配置', hint: '账号 · 代理 · OAuth' },
      { key: 'auth' as const, label: '授权检查', hint: 'Google 权限' },
    ],
  },
]

const pageTitle = computed(() => {
  if (tab.value === 'sites') return '网站管理'
  if (tab.value === 'settings') return '配置'
  return '授权检查'
})

const pageDesc = computed(() => {
  if (tab.value === 'sites') return '添加网站，自动开通并跟踪 GTM / GA4 / Search Console'
  if (tab.value === 'settings') return '账号、代理与 OAuth 都在这里，不用改配置文件'
  return '确认凭证有效，并能访问 GA / GTM 账号'
})
</script>

<template>
  <div class="shell">
    <aside class="sidebar">
      <a class="brand" href="#" @click.prevent="tab = 'sites'">
        <span class="brand-mark" aria-hidden="true"></span>
        <span class="brand-text">
          <span class="brand-name">Beacon</span>
          <span class="brand-sub">SEO OPS</span>
        </span>
      </a>

      <nav class="nav" aria-label="主导航">
        <div v-for="group in navGroups" :key="group.title" class="nav-group">
          <div class="nav-group-title">{{ group.title }}</div>
          <button
            v-for="item in group.items"
            :key="item.key"
            type="button"
            class="nav-item"
            :class="{ active: tab === item.key }"
            @click="tab = item.key"
          >
            <span class="nav-label">{{ item.label }}</span>
            <span class="nav-hint">{{ item.hint }}</span>
          </button>
        </div>
      </nav>

      <div class="sidebar-foot">
        <div class="foot-user">
          <span class="foot-avatar" aria-hidden="true">B</span>
          <div class="foot-meta">
            <span class="foot-name">Beacon</span>
            <span class="foot-ver">桌面版 1.0.0</span>
          </div>
        </div>
      </div>
    </aside>

    <div class="main">
      <header v-if="tab !== 'sites'" class="page-header">
        <div class="page-heading">
          <h1 class="page-title">{{ pageTitle }}</h1>
          <p class="page-desc">{{ pageDesc }}</p>
        </div>
      </header>

      <div class="page-body" :class="{ 'page-body-fill': tab === 'sites' }">
        <SitesView v-if="tab === 'sites'" />
        <SettingsPanel v-else-if="tab === 'settings'" />
        <AuthCheckPanel v-else />
      </div>
    </div>
  </div>
</template>

<style scoped>
.shell {
  display: grid;
  grid-template-columns: var(--sidebar-width) minmax(0, 1fr);
  height: 100%;
  background: var(--bg);
}

.sidebar {
  display: flex;
  flex-direction: column;
  background: var(--sidebar);
  border-right: 1px solid var(--sidebar-border);
  padding: 18px 12px 12px;
  min-height: 0;
}

.brand {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 2px 8px 18px;
  text-decoration: none;
  color: inherit;
}

.brand-mark {
  width: 30px;
  height: 30px;
  border-radius: 999px;
  background:
    radial-gradient(circle at 50% 46%, #fff 0 3px, transparent 3.5px),
    linear-gradient(145deg, #4589ff 0%, #0f62fe 100%);
  flex: none;
}

.brand-text {
  display: grid;
  gap: 1px;
  min-width: 0;
}

.brand-name {
  font-size: 15px;
  font-weight: 700;
  letter-spacing: -0.01em;
  line-height: 1.2;
  color: var(--text);
}

.brand-sub {
  font-size: 10.5px;
  color: var(--text-subtle);
  letter-spacing: 0.08em;
  text-transform: uppercase;
}

.nav {
  display: grid;
  gap: 16px;
  flex: 1;
  min-height: 0;
  align-content: start;
  overflow: auto;
}

.nav-group {
  display: grid;
  gap: 4px;
}

.nav-group-title {
  padding: 0 12px 4px;
  font-size: 11px;
  font-weight: 600;
  color: var(--text-subtle);
  letter-spacing: 0.04em;
}

.nav-item {
  display: grid;
  gap: 1px;
  width: 100%;
  text-align: left;
  padding: 9px 12px;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--text-muted);
  cursor: pointer;
  transition:
    background 0.14s ease,
    color 0.14s ease;
}

.nav-item:hover {
  background: var(--surface-muted);
  color: var(--text);
}

.nav-item.active {
  background: var(--accent-soft);
  color: var(--accent);
}

.nav-label {
  font-size: 13px;
  font-weight: 500;
}

.nav-hint {
  font-size: 11.5px;
  color: var(--text-subtle);
}

.nav-item.active .nav-hint {
  color: rgb(15 98 254 / 72%);
}

.sidebar-foot {
  padding: 12px 8px 4px;
  border-top: 1px solid var(--border);
  margin-top: 12px;
}

.foot-user {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 6px 4px;
}

.foot-avatar {
  width: 28px;
  height: 28px;
  border-radius: 999px;
  display: grid;
  place-items: center;
  background: var(--accent-soft);
  color: var(--accent);
  font-size: 12px;
  font-weight: 700;
  flex: none;
}

.foot-meta {
  display: grid;
  gap: 1px;
  min-width: 0;
}

.foot-name {
  font-size: 12.5px;
  font-weight: 600;
  color: var(--text);
}

.foot-ver {
  font-size: 11px;
  color: var(--text-subtle);
}

.main {
  display: flex;
  flex-direction: column;
  min-width: 0;
  min-height: 0;
  height: 100%;
  overflow: hidden;
  background: var(--bg);
}

.page-header {
  flex: none;
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 16px;
  padding: 24px 32px 8px;
}

.page-heading {
  min-width: 0;
}

.page-title {
  font-size: 22px;
  font-weight: 700;
  letter-spacing: -0.02em;
  line-height: 1.2;
  color: var(--text);
}

.page-desc {
  margin-top: 4px;
  font-size: 13px;
  color: var(--text-muted);
  line-height: 1.4;
}

.page-body {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  overflow: auto;
  padding: 12px 32px 40px;
}

.page-body-fill {
  overflow: hidden;
  padding-top: 24px;
}

@media (max-width: 820px) {
  .shell {
    grid-template-columns: 1fr;
  }

  .sidebar {
    border-right: 0;
    border-bottom: 1px solid var(--sidebar-border);
    padding-bottom: 8px;
  }

  .nav {
    grid-auto-flow: column;
    grid-auto-columns: max-content;
    gap: 8px;
    overflow-x: auto;
  }

  .nav-group {
    grid-auto-flow: column;
    grid-auto-columns: max-content;
  }

  .nav-group-title,
  .nav-hint,
  .sidebar-foot {
    display: none;
  }

  .page-header,
  .page-body {
    padding-left: 16px;
    padding-right: 16px;
  }
}
</style>
