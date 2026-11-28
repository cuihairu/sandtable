# SANDTABLE-UX-001 · 步骤一：功能清单（docs/ux/001-inventory.md）

2026-11-28。从代码/路由/组件反推 sandtable 双端（apps/web 工作台 + apps/desktop
Tauri 壳）现有全部功能面。每项含：功能名 / 入口 / 使用频率推断 / 依赖。
频率推断依据：核心工作流闭环（配置→执行→分析→导出）各环节频次最高；
配置编辑与过滤属高频日常维护；高级分析与数据查询属低频；
关于/快捷键/项目库等元操作属一次性或极少使用。

## 0. 双端关系（盘点前提）

- **Web 工作台**（apps/web：React 19 / Vite 8 / TS，V2 workbench shell）是全部界面。
- **桌面壳**（apps/desktop：Tauri 2，src-tauri）内嵌同一 web 工作台为前台，
  外加 native 命令面（与 wasm 逐值同构）、本地文件查询、原生文件对话框、
  下载拦截与去重、WebView 缩放。桌面定位：native 仿真无 wasm 的 64 replicates /
  200 预算门（lib.rs 命令面注释与 lib.rs 测试 optimize_and_surrogate_match_wasm
  的预算门分野段锁定）。
- 即「一套 UI、两种后端」：web 走 wasm 内核（apps/wasm），桌面走 native 命令
  （src-tauri/src：model/sim/sweep/optimize/query/window 六域 18 命令）。
- CLI（apps/cli）是独立第三入口，不在本次界面盘点范围（无界面），仅在数据契约
  对齐时被引用。
- design-system/（design-system/sandtable/MASTER.md + pages/experiment-workbench.md）
  是既有设计系统：视觉 token、组件行为、技能取舍均已成文，重构沿用不另起炉灶。

## 1. 壳层功能（AppBar / ActivityRail / ProjectExplorer / DocumentTabs /
StatusBar / GlobalTaskDrawer / 覆盖层）

| # | 功能名 | 入口 | 频率推断 | 依赖 |
|---|---|---|---|---|
| S1 | 五页导航（分析/参数/设计/任务/交换） | 左侧 ActivityRail（↑↓ 移动、Enter 激活）或命令搜索 | 极高（任何页面切换） | routing.ts PAGES；i18n nav.*；忙文档导航守卫 |
| S2 | 命令搜索（Ctrl/Cmd+K） | AppBar 命令框 / 全局快捷键；内容为 5 页 + 66 条 PARAM_REGISTRY 参数 + 项目库 | 中（跳转参数/页面的快捷路径） | overlays/CommandSearch.tsx；commands.ts 匹配 |
| S3 | 项目信息弹窗 | AppBar 项目名按钮 | 低（元信息查阅） | OverlayState.projectInfo |
| S4 | 打开项目（.sandtable / YAML） | AppBar 打开按钮（仅真实项目渲染） | 中（每次会话开始） | 文件选择 → projectDoc.readPickedFile；kernelCheck 快照 |
| S5 | 保存项目（.sandtable 打包） | AppBar 保存按钮（saveLabel 显示未保存/一致态） | 高（每次配置收口） | kernelCheck 全场景校验 → 打包；仅真实项目 |
| S6 | 项目库（创建/复制/归档/备注） | AppBar 项目库按钮；命令搜索内项目库条目 | 低（一次性管理） | projects overlay；projectGroups 数据源 |
| S7 | 关于/演示标注 | 演示模式 AppBar 演示徽章 | 极低（一次性） | i18n common.demoBadge |
| S8 | 语言切换（zh-CN / en） | AppBar LanguageSwitcher | 低（会话级） | state/localeStore；i18n 词典 |
| S9 | 项目浏览器（分组资源树：模型与配置/实验/结果集/数据交换） | 左侧 ProjectExplorer，可折叠、可拖拽调宽；底部口径说明 | 高（切换结果集/资源的主路径） | demoGroups vs projectGroups；PanelResizer；dirty/demoSource 标记 |
| S10 | 文档标签（DocumentTabs） | 工作区顶部标签条 | 中（多结果集并存时） | 活动文档状态 |
| S11 | 状态栏：项目/草稿保存态 | 底部 StatusBar | 中 | execFsm activeJob；draftSaved |
| S12 | 状态栏：任务队列入口 + 计数 | StatusBar 任务按钮 / GlobalTaskDrawer | 高（执行期间常驻） | runManager 单例（localStorage 持久化，切页不丢） |
| S13 | 状态栏：数据来源标注（演示/真实） | StatusBar | 低 | demoMode 派生 |
| S14 | 快捷键表（? 键/按钮） | StatusBar kbd ?；ActivityRail 底部设置钮 | 低（一次性查阅） | shortcuts overlay |
| S15 | 折叠浏览器/重置布局 | StatusBar ⤢ | 低 | 布局几何状态 |
| S16 | 全局快捷键 Ctrl+K / Ctrl+S / Ctrl+Z / Ctrl+Y | WorkbenchApp 全局键监听 | 高（保存/撤销重做/搜索） | 未保存导航守卫 |
| S17 | 未保存工作导航确认（ConfirmDialog） | 切页/切资源/切标签时触发 | 中（防丢草稿） | OverlayState.confirmNavigate/confirmClose |
| S18 | 确认重置全部 / 关闭项目 / 打开项目确认 | 壳层覆盖的确认流 | 低 | ConfirmDialog |
| S19 | 导出对话框（CSV/JSON/SVG，WB-02.09） | ExchangePage 向导按钮/各下载按钮 | 中（结果收口） | ExportDialog；demo/real 分支（doExport 真实运行 scopedRunCsv/Json + svg） |
| S20 | Toast 通知（成功/错误/信息） | notify('error'/'success'/'info') | 高（操作反馈） | state/notifications.ts → ToastStack |

## 2. 分析页（AnalysisPage.tsx，397 行；DemoAnalysisPage 为演示分支）

用户痛点主战场：单页渲染约 15 个区块、无页内分区导航、过滤能力仅 4 个下拉。

| # | 功能名 | 入口 | 频率推断 | 依赖 |
|---|---|---|---|---|
| A1 | 运行选择器 + 指标/横轴/过滤三下拉 + 下载 JSON + 生成设计报告 + 导出运行 | 页首工具条 | 高（每次分析起点） | runManager 列表；kernel bridges |
| A2 | 主图 ResponseChart（结果主视图） | RealResult 区首屏 | 极高 | results 数据；ProCharts 同款图表库 |
| A3 | 全指标迷你图组（每个指标一图） | RealResult 区 | 中 | results；分图口径（MASTER.md：不同单位分图） |
| A4 | 候选表 CandidateTable（参数/状态/各指标 mean·CI·区间/总判定；↑↓ 逐候选步进；复制；跳检查器） | RealResult 区 | 极高（逐候选审查核心动作） | kernel abCompare 判定；selection 状态 |
| A5 | 候选检查器 aside（候选 ID/可行性/参数快照/复制到草稿/内核约束/统计来源 run·baseline·plan-hash·model-schema·strategy·units） | RealResult 区右侧 | 中 | kernel 校验信息；metricDictionary |
| A6 | ProCharts 区（热力图/散点/OAT/Pareto） | RealResult 下方 section | 中低 | ProCharts 组件族 |
| A7 | 推荐区（区间 + 理由 + 弹性表） | section | 中 | kernel sweep_recommend |
| A8 | 约束台账 ConstraintLedgerSection | section | 低 | 约束定义 |
| A9 | 寻优/代理区 OptimizeSurrogateSection | section | 低 | optimize/surrogate 命令（web 走 wasm，有预算门） |
| A10 | 日常区（臂/重复选择 + win_rate/通胀表） | section | 低 | daily_aggregate |
| A11 | 日常队列 DailyCohortSection | section | 低 | 队列聚合 |
| A12 | 交叉重复 CrossReplicateSection | section | 低 | results 跨 replicate |
| A13 | 经济区 EconomySection | section | 低 | 经济指标 |
| A14 | 自定义 KPI 区 CustomKpiSection | section | 低 | kpi_validate/kpi_eval（红线：n<2 不给置信带、缺席不填 0） |
| A15 | 草稿区（每草稿 YAML 文本编辑 + 下载 yaml/json + CandidateComparePanel） | section | 中 | 草稿状态；abCompare |
| A16 | A/B 视图（判定行 + AbEffectChart + 8 列 facet 表 + 不可用列表） | A/B 模式切换 | 中 | kernel abCompare；种子错位守卫 |
| A17 | 超界比例告警（去重，模块级 Set + lastClearedJobId） | 页内联提示 | 低 | jobId 去重 |
| A18 | 演示分析页 DemoAnalysisPage | source=synthetic_demo | 低（演示路径） | demo/sampleProject |

## 3. 参数页（ParametersPage.tsx，576 行）

| # | 功能名 | 入口 | 频率推断 | 依赖 |
|---|---|---|---|---|
| P1 | 撤销/重做/存草稿 | 页首 actions | 高（编辑期） | 编辑历史栈；param/write 回写 |
| P2 | 参数过滤条：搜索/分组/仅改动/仅错误 + P1 元四开关（收藏/最近/缺元信息/元问题）+ 重置全部 | 页首过滤条 | 高（66 行参数表的定位命门） | ParamFilterBar；本地元信息存储 |
| P3 | 7 个编辑器入口钮（导入/成长公式/掉落/抽卡/行为/阶段，+YAML 高级编辑） | 页首右对齐按钮行 | 中 | 7 个编辑器 OverlayDialog；ParamImportWizard |
| P4 | 批量操作条（预览→kernelCheck→整批一次写回） | 选中行后出现 | 中 | BulkActionBar；applyParamEdits |
| P5 | 列菜单 + 复制选中 | 表头/右键 | 低 | ColumnMenu；剪贴板 |
| P6 | 参数表（66 行 × 6 列：名称/类型/基线/候选/差值/状态；单元格提交） | 页主体 | 极高 | PARAM_REGISTRY（paramRegistry.ts，66 条）；param/write；异步 kernelCheck（seq 守卫） |
| P7 | 参数详情 aside（聚焦行/元信息面板/单项重置/高级编辑/新建实验/跳到首个错误） | 页右侧 | 中 | 元信息；kernelCheck 错误 |
| P8 | 实时预览面板 | 页内 | 低 | 预览仿真 |
| P9 | 7 个编辑器对话框 + YAML 高级编辑（textarea ≥320px，解析错误保留原文本） | P3 入口 | 低中 | 编辑器组件族；param_apply |
| P10 | 导入向导 | P3 入口 | 低 | ParamImportWizard |

## 4. 设计页（DesignerPage.tsx，575 行）

| # | 功能名 | 入口 | 频率推断 | 依赖 |
|---|---|---|---|---|
| D1 | 项目配置编辑器（ProjectConfigEditors） | 页主体 | 高 | scenario 写回 |
| D2 | 实验名称 + 方法选择（A/B vs 扫描） | 01 区 | 高 | MethodSelect |
| D3 | A/B 分支：快照说明 + 参数差异表 | A/B 模式 | 中 | snapshotRun |
| D4 | 扫描分支：因子表（增删因子行/采样）+ SweepDesignPreview | 扫描模式 | 高 | planSweep 预览 |
| D5 | 情景表单（人口/时长/seed 编辑 + reps + 采样） | 扫描区 | 高 | applyScenarioLeaf |
| D6 | KPI 约束表（开关/类型/阈值，÷×100 百分比↔比率切换） | 扫描区 | 中 | 约束定义写回 |
| D7 | 依赖图 section | 页内 | 低 | 参数依赖关系 |
| D8 | 运行计划侧栏 + 提交执行（enqueue） | 侧栏 RunPlanSidebar | 极高（核心闭环终点） | A/B：kernelCheck→param/frozen→snapshotRun→runManager.enqueueRun(kind:'ab')；扫描：planSweep→kernelCheck→object/draft 写穿→snapshotRun→enqueueRun(kind:'sweep')；plan 预览门带 createPlanGate 版本戳 |
| D9 | 指标字典加载（一次性） | 页挂载 | 低（间接） | metricDictionary（8 内置指标） |

## 5. 任务页（RunsPage.tsx，78 行）

| # | 功能名 | 入口 | 频率推断 | 依赖 |
|---|---|---|---|---|
| R1 | 任务列表（订阅 runManager；取消/重试；空态引导去设计页） | 页主体 | 高 | runManager 单例；TaskList；retryJob |
| R2 | 项目模式运行快照登记簿（输入快照 + 产物路径） | 页顶部（state.project 时） | 中 | RunRegistry |
| R3 | 会话任务卡（runId/完成数/总数/replicates；打开结果→跳分析页并 setAnalysisJob） | 页下方 | 高 | setAnalysisJob；selection patch；navigate |

## 6. 交换页（ExchangePage.tsx，321 行）

| # | 功能名 | 入口 | 频率推断 | 依赖 |
|---|---|---|---|---|
| E1 | 导出向导入口（ExportDialog） | 页首主按钮 | 中 | WB-02.09 |
| E2 | CSV 导出行 | 页内 | 中 | demo/real 分支导出 |
| E3 | JSON 导出行 | 页内 | 中 | doExport scopedRunJson |
| E4 | Parquet 导出行（duckdb 转换） | 页内 | 低 | exportCsvAsParquet（duckdb-wasm 按需加载） |
| E5 | SVG 导出行（主图） | 页内 | 低 | svg 主图导出 |
| E6 | SQL 查询面板（duckdb-wasm 按需进包；演示候选注册为内存表） | 页内展开 | 低 | lib/duck.ts；QueryPanel；loadProjectCsvs |
| E7 | 本地文件查询（仅桌面：原生对话框多选或手输路径 → queryLocal 命令只读注册视图） | 页内（isDesktop 区块） | 低（桌面专属） | @tauri-apps/plugin-dialog；queryLocal（duckdb-rs，与 CLI query 同源）；视图名词根白名单 |
| E8 | 互通边界说明 | 页脚 integration-note | 极低（信息性） | i18n |

## 7. 桌面原生功能（apps/desktop/src-tauri，无独立界面，全经 web 前台调用）

| # | 功能名 | 入口 | 频率推断 | 依赖 |
|---|---|---|---|---|
| T1 | native 仿真（run_simulation 异步命令 + spawn_blocking + 逐 replicate Channel 进度 + replicate 边界取消） | 设计页提交（桌面端后端） | 极高（桌面核心执行） | sim.rs TaskRegistry；MAX_REPLICATES 结构化错误（先校验后分配内存） |
| T2 | 取消运行（cancel_run） | 任务列表/抽屉取消 | 高（执行中） | CancelFlag |
| T3 | 配置校验/参数读写/KPI/指标字典/A-B/日常聚合（model 域 10 命令） | 各页内核桥（桌面后端） | 高 | 与 wasm native 逐值一致（parity 测试锁定） |
| T4 | 扫描计划/候选/推荐（sweep 域 3 命令） | 设计页/分析页（桌面后端） | 中 | 桌面无预算门（定位） |
| T5 | 寻优/代理训练/预测（optimize 域 3 命令） | 分析寻优区（桌面后端） | 低 | 桌面无 wasm 200 预算门 |
| T6 | 本地 SQL 查询（query 命令，duckdb-rs 只读白名单） | 交换页本地文件区 | 低 | query.rs；is_ident 词根守卫；文件表函数/写语句拒绝；canonicalize 普通文件校验 |
| T7 | 原生文件对话框 | 交换页选文件/打开项目 | 中 | plugin-dialog |
| T8 | 下载拦截与落点去重（重名加序号，不静默覆盖） | 所有导出/下载 | 中 | window.rs WebviewBuilder decide-destination |
| T9 | WebView 缩放（Ctrl/Cmd + - = + / 0、Ctrl+滚轮，20% 步进 0.2–10） | 全局键 | 中 | window.rs 注入脚本；capabilities 放行 core:webview:allow-set-webview-zoom（缺失则 Linux/macOS 静默失效，有回归测试） |
| T10 | 自动更新器/签名证书 | （按拍板后置，未实装） | — | lib.rs 注释：后置 |

## 8. 演示/样例功能（低频率但构成首次体验）

| # | 功能名 | 入口 | 频率推断 | 依赖 |
|---|---|---|---|---|
| M1 | 内置样例项目（宝可梦案例 demoGroups） | 项目浏览器/命令搜索 | 首次会话极高 | demo/sampleProject.ts |
| M2 | 演示分析页 | 样例结果集 | 首次体验高 | DemoAnalysisPage |
| M3 | 演示徽章与数据来源标注 | AppBar/StatusBar | 低 | demoMode |

## 9. 频率分层汇总（重构依据）

- **高频（首屏候选）**：五页导航、候选表逐候选审查（↑↓）、主图、参数表定位与
  单元格编辑、过滤条、任务队列与进度、提交执行（enqueue）、保存项目、撤销/重做、
  项目浏览器切资源、命令搜索。
- **中频**：导出 CSV/JSON、迷你图组、推荐区、A/B 视图、草稿编辑、文档标签、
  打开项目、实时预览、批量操作、下载拦截反馈。
- **低频（二级/折叠候选）**：ProCharts 四图、约束台账、寻优/代理、日常区/队列/
  交叉重复/经济、自定义 KPI、YAML 高级编辑、7 编辑器对话框、导入向导、Parquet/
  SVG/SQL/本地文件查询、项目库、语言切换、关于、快捷键表、重置布局。
- **极低频（信息性/一次性）**：互通边界说明、桌面自动更新器（未实装）。

## 10. 盘点结论（与痛点对照）

1. 「页面信息太多」结构性为真：分析页单滚动流约 15 个区块（A2–A17），无页内
   目录/锚点导航，首屏无法只看到当前任务所需。
2. 「根本不知道怎么使用」结构性为真：首次会话只有演示徽章与样例项目暗示
   产品用途；无引导/空态教学/分步路径；五个导航项名称（分析/参数/设计/任务/
   交换）对冷启动用户不表达「我该先做什么」。
3. 「过滤不了」结构性为真：过滤能力散落在三处——分析页 4 下拉（运行/指标/
   横轴/过滤）、参数页过滤条（搜索/分组/改动/错误/元四开关）、项目浏览器分组；
   无跨区统一过滤/搜索；候选表无列过滤与保存视图；命令搜索（Ctrl+K）已
   存在但只导航页面与参数，不触发任何动作过滤。
4. 桌面与 web 双端共用同一 UI，桌面原生能力（T1–T9）经 web 前台透出，
   重构任何一侧都改的是同一批组件——这是「先清单后改码」必须双端并盘的原因。
