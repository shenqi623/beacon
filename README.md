# Beacon

**版本 1.0.0** — 本机桌面应用：把新站点自动接入 **GTM / GA4 / Search Console**，并可选择对接 **Strapi** 自动填写跟踪配置。

技术栈：**Tauri 2 + Rust + Vue 3**。配置与凭证保存在本机用户数据目录，不进安装包、不进仓库。

完整操作步骤见 [docs/使用手册.md](docs/使用手册.md)。

## 功能概览

- **可视化配置**：OAuth、代理、GA/GTM 账号；应用内「授权登录」获取 Refresh Token
- **一站式开通**：创建/复用 GTM 容器、GA4 属性与数据流，发布 GTM（含点击 / 出站 / 表单监听）
- **部署与验证**：联合检测 GTM 安装 + Search Console META；通过后自动提交验证并加入 GSC、提交 sitemap
- **Strapi 自动填写（可选）**：`PUT /api/globals/tracking-by-domain` 写入 `domain` / `gtmContainerId` / `googleSiteVerification`；失败可「重新自动写入」；成功后约 150 秒自动检查一次
- **运维能力**：失败从断点继续、预演模式、开通后健康检查

## 快速开始

### 安装使用

1. 安装或运行 `release/Beacon_1.0.0_x64-setup.exe` / `release/beacon.exe`
2. 在「配置」中填写 Client ID、Client Secret、GA/GTM 账号 ID（按需启用代理）
3. 点「授权登录」完成 Google 授权，再到「授权」页检查通过
4. （可选）打开「调用接口自动填写」，填写 Strapi Base URL 与 API Token 并保存
5. 在「站点」添加域名并开始执行

### 本地开发

要求：Node.js 22+、pnpm、Rust（stable）、Tauri 系统依赖。

```sh
pnpm install
pnpm tauri:dev
```

本地打包：

```sh
pnpm tauri:build
```

Windows 产物常见于 `src-tauri/target/release/bundle/nsis/`（如 `Beacon_1.0.0_x64-setup.exe`）；macOS 常见于 `…/bundle/dmg/`。可将 `beacon.exe` 与安装包拷到仓库根目录 `release/` 便于分发。

## 对接 Strapi（摘要）

Beacon 调用：

```http
PUT {BaseURL}/api/globals/tracking-by-domain
Authorization: Bearer <API_Token>
Content-Type: application/json

{
  "domain": "https://example.com",
  "gtmContainerId": "GTM-XXXX",
  "googleSiteVerification": "…"
}
```

- Body 为扁平 JSON（不要包 `data`）
- Token 需 **Global update**（或 Full access）
- CMS 需有匹配的 Site / Site Global；自定义路由需优先于核心 `PUT /globals/:id`
- 详见使用手册 **§3.5**

## GitHub 打包（Windows + macOS）

仓库已包含 `.github/workflows/build.yml`：

| 触发方式 | 行为 |
|---|---|
| Actions 页手动 **Run workflow** | 构建并上传安装包为 Artifacts |
| 推送标签 `v*`（如 `v1.0.0`） | 构建并创建 **Draft** Release |

矩阵目标：

- Windows x64（NSIS）
- macOS Apple Silicon（`aarch64-apple-darwin`）
- macOS Intel（`x86_64-apple-darwin`）

未配置 Apple 代码签名时，macOS 包为临时签名；部分系统下载后可能提示「已损坏」，需在本机按 Apple 文档处理或自行配置签名证书。

## 安全

- 不要提交 `.env`、`data/`、Client Secret、Refresh Token、Strapi API Token
- 正式授权请用应用内「授权登录」；`scripts/get-token.js` 仅为遗留脚本
- Secret 与 Token 仅存本机数据目录，不会完整回传到前端界面
