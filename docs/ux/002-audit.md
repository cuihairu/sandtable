# SANDTABLE-UX-001 · 步骤二：UX 审计（docs/ux/002-audit.md）

2026-11-28。对 V2 工作台（apps/web workbench，桌面/web 同一 UI）做界面与操作
合理性审计。证据截图在 `docs/ux/assets/`（1600×900，zh-CN，headless Chromium，
serve apps/web/dist@2026-11-21，构建晚于全部 UI 源码改动）。

## 0. 方法与技能说明（如实记录）

- 用户令点名三个技能：**impeccable / ui-truth-audit / popular-web-designs**。
  实际可用情况：本席技能库中只有 **impeccable**（已载入，v4.8.0，用其 critique
  流程）；`ui-truth-audit` 与 `popular-web-designs` **未安装在本席**，无法载入，
  不伪造其产出。审计框架改用 impeccable critique 的 Nielsen 10 启发式评分 +
  认知负荷清单 + persona 走查，覆盖用户令要求的五个维度（信息架构/导航深度/
  首屏密度/过滤能力/操作路径长度）。
- **双评估隔离**（impeccable critique 纪律）：评估 A（设计总监评审）由独立
  子代理（ux-designer）完成，不接触检测器输出；评估 B（确定性检测 + 浏览器
  证据）由 impeccable detect CLI + 页内 detect.js 叠加层完成。两者综合如下。
- 截图证据：五页首屏 + 分析/参数两页检测叠加层，共 7 张（assets/ 下同名 png）。
  页面滚动发生在内层容器（`.page-scroll`），整页截图与首屏一致——「长页面」
  以源码行数与 section 计数为证（AnalysisPage.tsx 397 行约 15 区块）。

## 1. 评估 B：确定性检测证据

**CLI 源码扫描**（`impeccable detect --json apps/web/src/workbench`）：

| 反模式 | 位置 | 严重度 |
|---|---|---|
| side-tab accent border（AI 生成 UI 的典型标记） | workbench.css:5 `border-left: 2px solid #a6bec7` | warning |

**页内 DOM 扫描**（detect.js 叠加层 + console）：

| 页面 | 反模式数 | 内容 | 证据 |
|---|---|---|---|
| analysis | 2 | OVERUSED FONT 横幅（正文 94% 集中在 inter 一族）；TINY BODY TEXT 标注 explorer 底部口径小字（10–11px） | analysis-overlay.png |
| parameters | 93（按渲染 DOM 逐元素重复计数，同型模式在 66 行表上放大；非 93 类不同问题） | 与上同类 + 表格密度问题 | parameters-overlay.png |

其余三页无新增检测发现；exchange 布局本身干净（五行等权 + 单主按钮，见
exchange-fold.png）。

## 2. 评估 A：设计总监评审（独立子代理，源码走查）

### 2.1 设计专门性判定

**壳层 authored、内容层 category-interchangeable，约 6:4。** IDE 壳
（ActivityRail + ProjectExplorer + DocumentTabs）是 VS Code 类别模板整体搬入，
但没回答「数值实验工作流哪五步」——五页顺序与用户任务流（设计→跑→分析）不一致
（runs 在 designer 之后；exchange 与任务无关却并列）。内容层是**功能清单式 IA**：
分析页 10+ 个纵向 section 依次堆叠、参数页 9 个筛选 + 7 个编辑器按钮平铺——
「所有能力都要可见」的工程立场，不是「某类用户在某任务下需要什么」的设计立场。
用户抱怨的「信息太多、过滤不了」正是这一层的直接成本。

### 2.2 Nielsen 10 启发式评分（总分 19/40，Acceptable 下缘）

| # | 启发式 | 分 | 关键问题（锚点） |
|---|---|---|---|
| 1 | 系统状态可见 | 2 | kernelCheck 异步校验无「校验中」态（ParametersPage.tsx:170-182） |
| 2 | 贴近真实世界 | 2 | 内核枚举直出 `hard pass/borderline/fail`（AnalysisPage.tsx:262）；检查器 hash 墙（AnalysisPage.tsx:301-311） |
| 3 | 用户控制与自由 | 2 | 三个确认弹窗文案共用 confirmOpenBody（WorkbenchApp.tsx:785-827） |
| 4 | 一致性与标准 | 2 | 三种「保存」概念并存（草稿/项目 zip/结构化编辑版本，ParametersPage.tsx:299-323）；「打开项目」与「项目库」同图标（AppBar.tsx:59-70） |
| 5 | 错误预防 | 3 | 全应用最强项：导航守卫回写 hash、提交单飞守卫（DesignerPage.tsx:227-231）、失效计划不落位 |
| 6 | 识别而非回忆 | 1 | demo/kernel/project/draft 四种模式态分散在 4 处弱信号（AppBar 徽标/explorer 圆点/StatusBar 文案/analysis 横幅） |
| 7 | 灵活与效率 | 3 | Ctrl+K 覆盖 5 页+66 参数+项目库；hash 深链带选择恢复；缺页面直达快捷键与最近命令 |
| 8 | 美学与极简 | 1 | AnalysisPage.tsx:254-396 单页无折叠堆 10+ section；默认页即最长页 |
| 9 | 错误恢复 | 2 | 错误能定位参数（jumpToKernelError 好），但多行失败塞瞬时 toast：`failures.join('\n')`（WorkbenchApp.tsx:316-318） |
| 10 | 帮助与文档 | 1 | 无首跑引导；空态只有一行字（AnalysisPage.tsx:147）；快捷键入口用 settings 图标（ActivityRail.tsx:65-72），语义错位 |

### 2.3 认知负荷清单（8 项，5 FAIL）

- FAIL 单决策点 ≤4 选项：ParamFilterBar 9 个 AND 筛选（ParametersPage.tsx:366-397）；
  分析页工具行 3 select + 5 按钮（AnalysisPage.tsx:258-268）；**7 个编辑器入口
  一字排开**（ParametersPage.tsx:398-406）。
- FAIL 渐进披露：分析 10+ section 全部默认展开、无锚点导航；7 编辑器常驻可见。
- FAIL 每视图一个主操作：分析工具行 5 个等权按钮；参数页标题行 3 + 7 = 10 个同级动作。
- FAIL 术语一致：同一 YAML 被叫「候选/场景/基线/草稿/配置版本」；「项目」既是
  文件又是项目库对象。
- FAIL 工作记忆 ≤5：提交一次实验需同时持有方法/因子域/samples/reps/场景/KPI
  约束/预算/实验名，分布在 5 个 section + 1 个侧栏。
- 部分 FAIL 动作反馈：写入有 notify，但校验中/计划计算中只在侧栏一处可见。
- PASS 智能默认值（因子域 ±20% 回退、yAutoDomain、全选仅作用可见项）。
- 部分 FAIL 状态外显：四模式态弱信号（见启发式 6）。

### 2.4 情绪旅程

启动（合成演示项目，正向）→ **默认落地即困惑峰值**（真实模式无 run 时分析页
空态只有一行字，用户不知道下一步是去设计页——「根本不知道怎么使用」在此定型）→
首次编辑焦虑（9 筛选 + 7 编辑器 + 66 行 + 切换确认弹窗）→ 长滚动疲劳（无折叠
无锚点，=「过滤不了」）→ 读数不信任（hash 墙对新手是「这不是给我看的」）→
出口：Ctrl+K 是被隐藏的救赎，无任何教学。

### 2.5 优先问题（P0–P3）

| 级别 | 问题 | 修法方向 |
|---|---|---|
| **P0** | **分析页信息架构塌方**：AnalysisPage.tsx:254-396 十余 section 纵向平铺无渐进披露 | section 收敛为 3 组（概览/证据/溯源）或右侧锚点目录；ProCharts/经济/寻优默认折叠 +「展开 N/M」 |
| **P0** | **参数页双堆叠决策面**：ParametersPage.tsx:366-406（9 筛选 + 7 编辑器 + 66 行同屏） | 主搜索常驻；其余 8 筛选进「更多筛选」popover 带激活数徽标；7 编辑器收进单菜单按域分组 |
| **P1** | **模式态不可识别**：demo/kernel/project/draft 四态 4 处弱标注（WorkbenchApp.tsx:529-535,641-748） | AppBar 单一模式胶囊（颜色+文案+点开解释），StatusBar/explorer 联动同色 |
| **P1** | **多行失败走瞬时 toast**（WorkbenchApp.tsx:316-318） | 持久「问题」面板（复用 GlobalTaskDrawer 抽屉机制），toast 只做入口，逐条 jump 定位 |
| **P1** | **首跑无引导**：默认页空态无下一步（AnalysisPage.tsx:147）；正确的空态引导「配置实验」反而放到了任务页（RunsPage.tsx:53-58） | 空态主按钮「跑一次演示实验/配置实验」；首屏给任务流三步指引 |
| **P2** | AppBar「打开项目」与「项目库」同图标歧义（AppBar.tsx:59-70） | 合并为「项目 ▾」单菜单（打开文件/项目库/保存） |
| **P2** | 内核枚举与 hash 墙直出（AnalysisPage.tsx:262,301-311） | 筛选选项本地化带计数；hash 收进「出处」details 默认收起 |
| **P2** | SVG 导出真实运行路径失败静默返回（WorkbenchApp.tsx:469-479） | 与演示路径同口径 notify |

### 2.6 Persona 红旗（节选，全文见子代理报告要点）

- **Alex（熟练用户）**：页面切换无直达快捷键（只有 Ctrl+K 二段式）；快捷键表
  仅 10 行（WorkbenchApp.tsx:941-954）；真实路径 SVG 导出静默失败；双项目入口
  辨析成本。
- **Jordan（首次用户）**：默认页空态无下一步；功能轨短标签仅 tooltip；
  「DEFAULT SCENARIO / baselineReadonly」域黑话未解释；7 个编辑器按钮无分组
  提示哪个该先碰。
- **Sam（键盘/读屏）**：CommandSearch listbox 无 aria-activedescendant
  （CommandSearch.tsx:76-92）；StatusBar 的 `?`/`⤢` 图标按钮缺 aria-label
  （StatusBar.tsx:65-70）；正文字号 13/12/10-11px 无 UI 缩放选项；explorer 的
  dirty/demoSource 仅色点+title。

### 2.7 优势（保持项）

1. 守卫与撤销纪律真实一致（导航守卫回写 hash、单条历史栈、提交防双击）。
2. 出处透明度严格（每图带 kernel·run id 源标；导出信封与界面同口径）。
3. 键盘地基已打好（skip-link、roving focus、表格 ↑/↓、快捷键对话框）。

## 3. 五个审计维度结论（用户令要求）

| 维度 | 结论 |
|---|---|
| 信息架构 | 功能清单式，非任务流式；五页顺序与「设计→跑→分析」不一致；分析页 15 区块无分层 |
| 导航深度 | 页间 1 跳（平坦，好）；页内深层（编辑器对话框/高级编辑/溯源 details）入口常驻但无分组，等于「浅导航+平面轰炸」 |
| 首屏密度 | 分析页空态近似空白（首跑无引导）；有 run 后首屏被 15 区块淹没有效信息；参数页首屏 9 筛选+7 按钮+66 行 |
| 过滤能力 | 散落三处（分析 4 下拉/参数 9 筛选/explorer 分组），无跨区统一过滤；候选表无列过滤无保存视图；Ctrl+K 只导航不过滤内容 |
| 操作路径长度 | 核心闭环 设计→提交→分析 路径短（enqueue 后打开结果 1 跳）；但高频辅助动作（导出/找参数/过滤）路径被淹没在平铺控件里 |

## 4. 审计总结论

骨架（守卫、出处、键盘）专业级；内容层按「能力清单」而非「任务流」组织，
默认路径堆满未分层决策点（19/40，启发式 8/6/10 三项 ≤1 分直接对应用户三连
抱怨：不会用/信息太多/过滤不了）。先修 P0 两处 IA（分析页折叠收敛 + 参数页
筛选/编辑器收敛）+ P1 首跑引导，用户三连症状可同时缓解大半。
确定性检测另有 workbench.css:5 side-tab 边框一处（重构时顺手消除）。

## 5. 环境与清理记录

- 证据服务器：python3 http.server 127.0.0.1:5273 serve apps/web/dist
  （后台运行中，后续步骤复用；停止方法 `kill` 5273 端口进程）。
- impeccable live-server 已 stop（8400）；页内注入用 addScriptTag 引入
  detect.js，项目 HTML 无残留 script tag。
- chromium：~/.cache/ms-playwright/chromium-1255（playwright 模块借自全局
  @playwright/mcp 安装）。
