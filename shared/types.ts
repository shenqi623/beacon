export interface Settings {
  gaAccountId: string
  gtmAccountId: string
  timeZone: string
  currencyCode: string
  gtmWriteIntervalMs: number
  gscVerifyRetryIntervalSec: number
  gscVerifyMaxAttempts: number
  proxyEnabled: boolean
  proxyUrl: string
  /** 等待部署前向 Strapi 推送 GTM ID + META content */
  strapiEnabled: boolean
  /** 例如 https://cms.example.com */
  strapiBaseUrl: string
}

export type SettingsErrors = Partial<Record<keyof Settings, string>>

export interface CredentialStatus {
  clientId: boolean
  clientSecret: boolean
  refreshToken: boolean
  strapiApiToken: boolean
}

export interface SettingsResponse {
  settings: Settings
  credentials: CredentialStatus
  dataDir?: string
}

export interface SaveConfigPayload {
  settings: Settings
  clientId?: string
  clientSecret?: string
  /** 仅非空时覆盖；完整值不会回传到前端 */
  strapiApiToken?: string
}

export interface AuthCheckItem {
  key: 'credentials' | 'token' | 'scopes' | 'gaAccount' | 'gtmAccount' | string
  label: string
  ok: boolean
  message: string
}

export interface AuthCheckResult {
  ok: boolean
  checkedAt: string
  items: AuthCheckItem[]
}

export interface OAuthStartResult {
  message: string
  grantedScopesOk: boolean
  missingScopes: string[]
}

export interface RuntimeInfo {
  mode: 'tauri' | 'web'
  sitesReady: boolean
}
