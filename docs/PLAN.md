# Long Tail Hackathon — 参赛计划与口径

## 赛事事实（2026-12-07 官方页核实）

- 名称：Long Tail: a CoinGecko API Hackathon on Solana（Superteam Earn × CoinGecko API）
- 窗口：12-01 ~ **12-15 23:59 UTC**（北京 12-16 07:59）
- 结果：12-22
- 赛道：5 个，每赛道 5 名，**共 25 名**
  - Analytics, Data & Media / AI Agents / Consumer Apps / Trading & Financial Markets / Seeker Mobile Apps
- AI Agents 赛道奖金：**1st $3,000 USDC**、2nd $2,000 USDC、3rd $1,250 USDC、4th/5th 仅 1 年 Lite API plan
- 提交物：公开 GitHub 仓库、≤3 分钟 demo 视频、CoinGecko API 角色说明、Solana 用法说明、团队 X handles
- 报名/提交：https://superteam.fun/earn/hackathon/long-tail
- 官方页当前显示奖池 $125,000+（$31,250 USDC + $90,432 API plans + 8 Seeker phones）

## 我们选 AI Agents 赛道的理由

1. 复用 BOUNDED / 履约罗盘已验证的叙事：**agent 只提议、确定性 governor 裁决、全程审计**——这是我们的强项，不是临时编的。
2. "碰不到你的钱"是真实架构（vault 是 program PDA，agent 无提款权），不是口号。
3. CoinGecko 角色真实且必要：它是唯一市场数据源，价格快照进链上哈希链；不是塞个 API 凑数。
4. 不碰 KYC、不碰真实资金、不需要用户本人操作即可完成本地开发和演示。

## 已完成（2026-12-07）

- [x] 官方规则核实（交叉验证官方页 + Superteam  announcer + 第三方聚合）
- [x] Rust SBF governor：4 条指令（initialize / set_agent / propose / execute）
- [x] `cargo-build-sbf` 成功，产物 153KB `.so`
- [x] `cargo test --lib` **9/9 通过**：规则五路径 + 哈希链 + borsh 布局对齐 Node 客户端偏移
- [x] Node agent：CoinGecko 客户端 + 长尾选币 + 离线快照兜底
- [x] `npm run demo` 决策轨迹跑通
- [x] 单文件 dashboard：市场 / 决策轨迹 / governor 状态 / 三种拒绝演示
- [x] `.gitignore` 排除测试私钥、`node_modules`、`target`

## 待办

- [x] 测试路线止损：test-validator 撞 Windows `SeLockMemoryPrivilege`（错误 1314），LiteSVM 撞 `blst` MASM 汇编（llvm-ml 不认）→ 按铁律不改系统配置，改纯逻辑单测，覆盖相同分支
- [ ] 提交公开 GitHub 仓库（推前做密钥/PII/路径审计）
- [ ] 录制 ≤3 分钟 demo 视频（CDP 截帧 + ffmpeg）
- [ ] 填提交表单：GitHub 链接 / 视频 / CoinGecko 角色 / Solana 用法 / X handles
- [ ] devnet 实部署（可选加分项；需用户本人提供钱包与少量 SOL）

## 口径纪律

- 离线演示数据是**样例快照**，对外必须明说，不得说成实时行情。
- 未部署 devnet 前，不能宣称"已上线"；只能说"本地验证通过 / 可部署"。
- 视频里若显示 devnet 部署地址，必须是真实部署结果，不能用虚构 pubkey。
- X handles 按用户真实账号填，不编造。

## 时间线策略

- 12-07（今天）：本地代码 + 测试 + 文档 + 视频，全由 agent 推进，不占用户白天时间。
- 12-08 ~ 12-12：用户晚间/周末做公开仓库确认、devnet 部署（可选）、提交表单。
- 12-13 ~ 12-15：缓冲，处理审核/补件。
- 12-22：等结果。

## 复用资产

- 叙事骨架：BOUNDED 终榜第 3 的 governance 评语（"Strongest governance design"）——**只作内部参考，公开材料不写名次**。
- 视觉/录屏：履约罗盘那套 CDP 截帧 + ffmpeg 流程。
- Solana 工具链：Agave CLI 4.3.2 + platform-tools v1.37/v1.57（本地缓存）。
- Windows 构建：需显式配置 MSVC 链接器，并用 `env -u BASH_ENV ...` 绕开 shell shim（详见本地开发笔记）。
