# 更新日志 (Changelog)

本文档记录 OpenRevo 项目的所有重大更新、功能特性、问题修复与硬件兼容性演进。
版本格式严格遵循 [语义化版本 2.0.0 (Semantic Versioning)](https://semver.org/lang/zh-CN/)。

---

## [0.9.9] - 2026-12-03

### 🌐 统一多语言国际化引擎与多语言支持 (Unified i18n Engine & Localization)
- **统一 JSON 国际化引擎与运行时热切换**：
  - 引入基于 `locales/*.json` 的统一 i18n 引擎，支持 Slint 运行时通过 `rev + tr` 机制实时热切换语言并加载外部自定义语言包；
  - 在 Slint 与 React 设置界面新增语言列表手动刷新按钮，支持热重载外部新增语言文件；
  - 全面对齐 React/WebView2 前端、内置调优预设名称、BIOS 超频状态、Tauri 托盘及 Win32 原生托盘挂件锁文本的多语言本地化。
- **俄语支持与插件双语化**：
  - 新增俄语（`ru-RU`）完整语言包（PR #216）；
  - 支持插件 `manifest.json` 国际化字段解析，并为 `battery-hardware-limit` 与 `gpu-curve-tuner` 示例插件补充中英双语支持。

### ⚡ 功耗调度、显卡状态与遥测优化 (Power, GPU & Telemetry Fixes)
- **宽范围 cTGP 修复与自定义功耗叠加**：修复 Wide cTGP 启动阶段竞态条件，并在自定义模式中新增功耗叠加（Power Overlay）选择器。
- **真实显卡模式同步**：修复 Slint 界面启动时读取配置默认值而非真实硬件显卡模式（MUX 状态）的问题。
- **按需遥测轮询与退出重置**：将后台遥测轮询改为按活跃消费者门控以降低空闲开销，并在程序退出时重置 Slint 窗口可见性状态。

### 🔧 工程与发布调整 (Chore & Release)
- 将 GitHub Actions 发布工作流调整为手动触发（`workflow_dispatch`），补充 QQ 3 群入口，主版本号升级至 `0.9.9`。

---

## [0.9.8] - 2026-11-26

### 🏗️ 内核大一统与 HAL 架构演进 (Core Consolidation & Chassis Architecture)
- **核心能力全量收拢至 `openrevo-core`**：
  - 将硬件驱动、HAL 与硬件钥匙库（Vault）、`system` 系统服务子系统以及进程内 NVML 显卡遥测采样全量收拢至 `openrevo-core`，Tauri 宿主层精简为 Re-export 门面，并强制执行 `get_global_ec` 单例约束。
  - 修复声明式外部驱动路径解析（`get_config_dir`）；Release 构建启用 Thin LTO 与并行代码生成单元优化编译速度与产物体积。
- **中央机箱架构分级 (`ChassisArchitectureTier`) 与老模具全系兼容**：
  - 基于 NVRAM 硬件真实信息建立统一的机箱架构分级基准；
  - 完整补齐 **10/20 系前代 Pascal/Turing 同方模具**原生功耗调控支持，修复 **30 系 Ampere 模具**的 `RamFan1p5` 风扇曲线控制、Dynamic Boost 上限与原厂预设逻辑对齐。

### 🧩 插件守护引擎与显卡曲线调谐 (Plugin Watcher Hub & GPU Curve Tuner)
- **通用原子化 Watcher 守护引擎**：
  - 统一插件发现至权威配置目录，支持原生开机自启 Watcher 生命周期、存储感知基线还原（Storage-aware baseline hydration）、`any`/`all` 复合条件判断及全生命周期自愈；
  - 泛化 `WatcherAction`（支持 `call_command`），将插件 Watcher 触发、动作与日志路由至 `PLUGIN` 标签，并同步更新用例 12 开发文档。
- **`gpu-curve-tuner` 显卡 V/F 曲线调谐深度打磨**：
  - 解锁 NVAPI V/F 曲线钳位并将默认频率偏移上限提升至 +500 MHz；
  - 支持交互式曲线编辑、动态预设高亮状态、保留出厂基线并隔离手动拖拽草稿防止过早写入硬件；
  - 修复平锁降压电压不匹配问题，模式切换时若未启用调谐器则跳过 GPU 频率重置并支持自动重申（Auto-reaffirm），优化控制台日志语义配色。
- **内置插件完善**：为电池限充与显卡调谐插件声明基线 Watcher，修复电池限充插件 RPC 通信。

### 🛠️ 硬件与 EC 架构深度兼容 (Hardware Architecture & Legacy EC Compatibility)
- **宝龙达（Bitland ODM）模具原生测温与全链路打通**：
  - 彻底根除蛟龙 16 Pro (MRID6-23)、无界 14 Pro 等机型因 BIOS 缺失标准 ACPI Thermal Zone 导致 CPU 温度无法读取、固定死锁 50°C 假数据的问题；
  - 遥测心跳核心打通声明式 HAL 驱动，优先调用原生 WMI Mailbox（Method 22 / 0x16）获取高精度硬件真实温度，并在 `CpuMonitor` 后台守护线程增加自适应 Fallback 补丁与实时同步。
- **30 系列前代模具（Pascal / Turing / Ampere）风扇与强冷自愈**：
  - 重构 `is_legacy_dual_mode_ec()` 硬件探测优先级，引入独立显卡代际（$\le 30$ 系）与处理器型号（Intel 11 代及更早、AMD 5000 系列及更早）双重硬件真理优先断言，精准识别 i7-11800H + RTX 3070（深渊幽灵/深海幽灵、GM5T/GK5T 模具）；
  - 严格隔离现代 16 点 `RamFan1p5` 曲线注入，杜绝破坏前代 EC 状态机导致的风扇锁死 1000 RPM 及显卡风扇停转；
  - 自适应切换 30 系列专属全字节一键强冷（`0x50` 开启 / `0x10` 关闭）与基准复位，恢复硬件内部 ROM 温控曲线自治。
- **宝龙达机型深度特性对齐**：
  - 极客调优面板为宝龙达机型补齐 cTGP 动态功耗下调滑块，状态总览对齐风扇锁定转速卡片，模式切换自动联动解除风扇锁定。
- **风扇通道、转速基准与功耗策略加固**：
  - 适配无界等单通道/联动风扇（Linked Fan Channels）的实时曲线与控制逻辑，修复切模式或应用方案时误置隔离位的问题（PR #174）；
  - 将低于 150 RPM 的 EC 基准转速视为 0 RPM 停转（PR #195），修复风扇独立输出门禁、平滑过渡（Ramp Speed）下拉菜单与曲线编辑锁定对齐；
  - 修复同方 EC 自定义模式时序竞争导致的狂暴预设覆盖、重启回归及声明式自定义风扇曲线/功耗上限不同步；确保基础 `set_power_mode` 不被旁路且与狂暴子模式失败解耦；
  - 解耦狂暴超频（Turbo OC）持久化、修复开关抖动，Slint 端新增狂暴 GPU 超频滑块并按支持情况动态显隐；将默认 GPU 显存超频偏移重置为 0 MHz（自动修复历史 500 MHz 残留）。
- **显卡模式安全锁、电池与热键外设**：
  - 统一对齐 Slint 主界面与迷你抽屉的独显/混合双模互斥锁、动态刷新率及超极本原生核显（iGPU）检测；
  - EC 轮询器屏蔽电池限充状态掩码位（PR #188）；
  - 新增 `Fn+Sc` 180° 屏幕翻转、`Fn+F4` Wi-Fi 开关与摄像头物理遮蔽（e-shutter）热键及原生 OSD 反馈，移除 `VK_F24` 避免 `Fn+F5` 触控板按键误触 Wi-Fi；保留 Q 键指示灯亮度钳位并改用按位切换强冷。

### 🎨 多模态主题引擎与全域换肤系统 (Multi-Mode Theme Engine & Design System Tokens)
- **Slint 全域设计系统 Tokens 化**：
  - 主控制中心与游戏 OSD 浮窗全面收拢至语义化 Tokens（`Theme` 契约），提供标准皮肤演示包“奶油纸杯 (`theme-cream-cup`)”；
  - 创新支持单套皮肤包内集成 **Light（明亮）/ Dark（深色）/ Mono（极简黑白）** 三态色调实时热切换；
  - 完善第三方插件开发指南，发布 Slint 统一样式体系与紧凑型 OSD 适配规范。
- **原生 HSV 调色盘与视觉体验**：
  - 键盘 RGB 工坊引入纯原生 HSV 调色盘弹窗，彻底规避平台原生系统取色器遮挡与卡顿；修复 Mono 极简主题下欢迎仪式按钮对比度。
  - 皮肤与挂件生态解耦，严格隔离轻量皮肤包与常驻 Wry 挂件进程。
- **背景透传、主题可读性与桌面挂件**：
  - 支持启用背景图时右侧工作区透明以透出原生壁纸，支持迷你抽屉独立背景图、透明度配置及自动回退共享机制；
  - 修复浅色模式文字对比度、下拉弹窗空白、`cream-cup` 悬浮层对比度及 OSD 渐变；
  - 桌面挂件新增双轨穿透拖拽兼容性、递归子窗口 `WS_EX_TRANSPARENT` 穿透与 Slint 遥测注入管线。

### ❄️ 蓝牙水冷机与外设通信健壮性 (Bluetooth Water Cooler & BLE Hardening)
- **彻底根治水冷魔盒断开重连假死**：
  - 手动断开时强制释放 WinRT、GattSession 与系统句柄，清除 Windows 底层错误缓存；
  - 重连时采用全新非缓存通道并精准匹配 Nordic UART Service (NUS) UUID 广播，实现即插即拔级秒级自愈。
- **水冷温控曲线防呆防护**：
  - 非智能温控模式下自动置灰并禁用温度曲线编辑，防止误调导致水泵转速脱缰。

### 🖥️ 原生 Slint 交互细节与功能对齐 (Slint UX & Feature Parity)
- **显卡模式切换（MUX Switch）系统重启全链路打通**：
  - 修复切换独显直连/混合输出弹窗点击“立即重启电脑”无响应缺陷，正确贯通跨层级回调参数并触发高优先级 Win32 极速关机重启命令。
- **显示与色彩管理加固**：
  - 显卡页面增加原生滚动容器（`Flickable`）与滚动条指示器，根治小分辨率屏幕下卡片遮挡截断；
  - 修复屏幕色彩增强微调时意外篡改并丢失系统当前已激活的原厂 ICC 校色文件的问题；
  - 抽屉栏与主面板实时联动 Windows 物理屏幕真实亮度，告别 76% 硬编码假数据。
- **键盘背光与硬件拓扑管理**：
  - 消除键盘背光滑块 0 档死区，最低档从 1 档起步，提升亮度时自动联动开启背光总开关；
  - 修复跑马灯 BRFX 脚本语法错误，杜绝切换键盘引擎时的选项回弹；
  - 支持冷启动键盘背光自动恢复（PR #180）并防止已关闭的键盘背光开机自启复亮；规范单色白光背光目标值并解除同方超极本 ACPI 事件监听阻塞；
  - 解决无界 15X Pro 单区 RGB 探测与 EC 旁路、苍龙 16U 等机型 EC 盾牌 Logo 不亮、曜世 16 Super 字母 Logo 误判问题；重构硬件拓扑覆盖热重置（Sovereign Hardware Topology Override）并实现双端 GUI 同步。
- **调优、字体与原生界面交互修复**：
  - 强制 Slint 全局默认字体回退链包含微软雅黑（Microsoft YaHei），消除中文缺字与乱码；
  - 为自定义性能调节抽屉增加原生拖拽把手（`WindowMoveArea`），补全极客自定义调校方案重命名弹窗（Modal）、下拉框双向绑定及原厂功耗预设动态绑定；
  - 修复显卡页横向溢出，抑制 Win11 边框/圆角伪影，规范赞助链接回调与幂等遥测消费；
  - 增加严格的微调防抖门禁，消除双击超性能、动态功耗及温度墙开关引发的状态机振荡；
  - 迷你抽屉栏（Mini Drawer）在失去焦点（on blur）时自动平滑收起。

### 🛡️ 进程生命周期与常驻守护加固 (Process Lifecycle & Reliability)
- **单例唤醒、OSD 按需生命期与原厂接管修复**：
  - 增加进程 PID 僵尸探测与健康嗅探，主进程意外挂起时自动接管复苏；
  - 游戏 OSD 改用按需生命周期（含 30 秒空闲看门狗与防闪烁样式初始化），将伴生子进程强制绑定至 Windows Job Object 作业对象，杜绝孤儿进程残留与启动误弹强冷提示；
  - 紧凑型 OSD 浮窗精简副标题冗余展示；修复原厂控制中心接管/恢复逻辑反转问题。
- **Win32 原生托盘自愈**：
  - 监听系统 `TaskbarCreated` 消息，在 Windows 资源管理器（Explorer.exe）崩溃重启后自动重建托盘图标；修复托盘点击误触发迷你抽屉收起的问题。

---

## [0.9.7] - 2026-11-11

### 🚀 Slint 原生主控中心全量跃迁与 4MB 极致常驻 (Native Slint Architecture & Ultra-low Footprint)
- **告别繁重 Web 运行时，全端原生 Slint 控制面板上阵 (`openrevo-main`)**：
  - 彻底摆脱对传统大内存 WebView2/Chromium 运行时的强依赖，全量上线由 Rust + Slint 构建的原生桌面主控中心。
  - **极致后台常驻**：解耦后台守护引擎与 GUI 框架，采用纯 Win32 消息循环与原生系统托盘，结合 Windows 内存工作集主动修剪（`EmptyWorkingSet`），后台待机物理内存工作集从 80MB~150MB+ 剧降至 **~4MB**。
- **窗口生命周期与渲染表面（Surface）健壮性攻坚**：
  - **HWND 精准锚定**：重构线程窗口检索算法，严格校验窗口标题与物理尺寸，彻底排除 0×0 隐藏辅助消息窗口导致的生命周期截获失效。
  - **根除最小化恢复透明镂空顽疾**：
    - 针对 Windows DWM 丢弃离屏 Surface 与 Slint 软件渲染器脏矩形增量优化引发的“从任务栏拉回后界面大面积透明镂空、鼠标划过元件才冒出”现象进行深度根治；
    - 严格收窄 `WAS_MINIMIZED` 生命周期门禁，仅在物理最小化还原的唯一瞬间派发全量重绘；
    - 彻底移除会导致宽度漂移的物理 1 像素抖动与引发画面微闪的透明度脉冲，实现最小化拉回时 100% 满血瞬间重绘，零闪烁、零尺寸漂移。
- **全系统核心功能模块原生移植与重构**：
  - **状态总览 (Overview)**：核心硬件实时遥测、风扇双转速看板、一键强冷及快捷设备开关矩阵。
  - **显卡模式调控 (GPU Mode)**：独显直连 (dGPU) / 混合输出 / 纯集显低功耗一键切换与防呆确认；集成屏幕色彩增强微调弹窗及同方原厂云端 ICC 校色文件检索与多色域一键应用。
  - **电源与性能释放 (Power)**：CPU/GPU 动态功耗墙滑块微调、均衡模式 Dynamic Boost 独立调控、狂暴子模式（Turbo Submode）跨进程状态机同步；屏幕刷新率统一合并至显卡调控并支持多显示器独立切换。
  - **RGB 灯效工坊 (Lighting Studio)**：单区全彩/单色白光/四区/独立 ITE 8291 USB 芯片全系适配；彻底根除闲置超时熄灯（Idle Dimmer）在单区/白光机型下的反噬死锁与呼吸状态清零异常。
  - **水冷魔盒 (BLE)**：外置水冷机蓝牙低功耗温控联动，首创“主动冲刺 + 零射频被动广播监听（Passive Watcher）”双模架构，通电瞬间即连，彻底根除蓝牙音频丢帧爆音与温控曲线手柄回弹。
  - **系统通用设置 (System)**：开机自启、原厂控制台互斥接管、深色/明亮/Mono 黑白双主题适配与数据目录安全迁移。

### 🧩 正交混合插件架构 (Orthogonal Hybrid Plugin Architecture - WebView2 + Slint)
- **双引擎正交混合生态**：
  - 首创正交双引擎插件体系，同一套插件协议规范既能无缝兼容经典 Web 技术栈（HTML5/JS/Vue/React），又能原生承载高能效纯 Rust + Slint 扩展。
- **桌面独立挂件生态 (Desktop Widgets)**：
  - 支持免安装、轻量化的桌面独立悬浮小挂件，具备无边框透明阴影穿透、`WindowMoveArea` 丝滑拖拽与多窗口级联生命周期管控；
  - 推出官方演示桌宠伴生挂件 `revo-pet-companion`，支持随系统开机自启静默恢复与主程序退出时级联销毁。
- **全总线协议与遥测通信贯通**：
  - 插件内核全链路打通，通过 `window.parent.__OPENREVO_BRIDGE__` 与原生 IPC 提供完整的 Raw EC 多协议网关（TongfangDirectEc / GenericAcpiWmi / BldWmiMailbox）、双向事件总线及实时遥测广播。

### 🧠 LLM 神经网络中枢与 AI 硬件调控 (LLM Hardware Gateway & Revo-LLM-Hub)
- **原生 AI 硬件工具调用底座**：
  - 推出原生 AI 硬件网关服务及 `revo-llm-hub` 官方插件，支持用户自由配置各大主流大模型 API 节点与专属密钥；
  - 赋能大模型通过标准化 Function Calling 接口感知硬件实时工况（温度、功耗、风扇转速）并由 AI 自动化执行模式切换、风扇强冷与个性化灯效控制。

### 🔄 双轨增量自动更新 (Dual-Track Auto-Updater)
- **稳定/尝鲜双通道支持**：
  - 全新设计双通道更新体系，用户可自由选择切换“稳定通道 (Stable)”或“尝鲜通道 (Beta)”；
  - 配备多源智能镜像测速拉取机制，原生适配 Slint 原生界面与 Web 双端，支持一键热下载、SHA256 校验与无感替换升级。

---

## [0.9.6] - 2026-11-01

### 🧩 核心引擎 SDK 架构前置改造与跨平台门面就绪 (Core SDK & Slint Readiness)
- **统一引擎调度门面 (`OpenRevoEngine`)**：
  - 于 `openrevo-core` 建立统一的引擎 Facade，收拢硬件信息嗅探 (`get_hardware_snapshot`)、性能模式切换 (`set_power_mode`)、功耗预设查询 (`get_power_presets`)、灯效管理及遥测启停，为纯 Rust Slint 前端及未来第三方多语言 SDK 奠定稳固契约。
  - 支持实例与全局懒加载单例模式 (`OpenRevoEngine::global()`)，无侵入兼容现有各级模块。
- **跨平台依赖条件编译隔离 (`cfg(windows)`)**：
  - 将 `windows` crate 全面收归至 `[target.'cfg(windows)'.dependencies]`，为 Linux 编译 `libopenrevo_core.so` 扫除 Windows 平台符号障碍。
- **强类型与 FFI 友好事件系统 (`CoreEvent` / `CoreEventSink`)**：
  - 新增强类型枚举 `CoreEvent`，抽象物理性能模式按键切换、风扇强冷、OSD 触发、遥测推流与水冷状态变更。
  - 支持 `CallbackEventSink` 闭包与标准 C 函数指针委托转译，解耦各类 UI 框架依赖。
- **安全生命周期与优雅退出 (Graceful Lifecycle)**：
  - 提供显式 `shutdown()` 与原子状态指示，确保外部动态链接库加载或宿主关闭时所有常驻监控线程优雅退出。

---

## [0.9.5] - 2026-10-30

### 🚀 显卡仿小飞机 V/F 曲线降压超频与生态解耦 (GPU Curve Tuner & Host Isolation)
- **官方演示插件上线 (`gpu-curve-tuner` v1.0.0)**：
  - **纯用户态免安装小飞机**：直接基于 Windows 原生 `nvapi64.dll` 通道，无需安装或常驻 MSI Afterburner，即可物理接管 NVIDIA 显卡 127 个硬件锚点的核心与显存频率。
  - **交互式 Canvas 127 点 V/F 电压频率曲线渲染**：支持直观的可视化曲线拖动调谐、拐点平滑延伸与多档位预设（850mV@2250MHz、875mV@2450MHz、900mV@2600MHz 等）。
  - **单调性与安全边界硬门禁**：内置 <= 25MHz 凹坑单调性断言与 [-500, +300]MHz 频率保护区间，杜绝误操作导致花屏死机。
  - **沙箱存储独立持久化**：全面接入 `plugin_storage` 沙箱文件系统与 `OPENREVO_TELEMETRY` 遥测事件广播。
- **宿主模式切换与参数防冲安全门禁 (Super Perf Isolation Guard)**：
  - **彻底修复小飞机超频被 OpenRevo 覆盖冲掉的顽疾**：为 `apply_live_custom_tweak` 与 `ec_mode` 模式调度器增加严格的 `super_perf` 门禁。未开启超性能时，OpenRevo 绝不碰 NVAPI 频率，彻底放权给小飞机与独立调谐插件。
  - **双向事件总线实时同步**：宿主与插件任意一端修改 GPU 核心/显存频率，均通过 `gpu-clock-offsets-changed` 事件实时双向广播同步，面板滑块与插件实时联动。


### 🛡️ 13/14代 CPU 寿元卫士官方插件 (CPU Guardian Plugin)
- **专为 13900HX / 14900HX 打造的防缩缸调谐中心 (`cpu-guardian`)**：
  - **合规依附 Intel 官方 7.14 内核通道**：通过极简伴生桥接 `revo-xtu-bridge` 与官方 `XTU3SERVICE` 建立 RPC 通信，严禁任何可能引发 `0x50` 蓝屏的第三方脱机裸起，100% 保留微软 WHQL 认证设备树安全性。
  - **大核睿频削峰与稳态降压**：提供预先验证的“稳态长寿档（5.3G 削峰 + 稳降 60mV + 280A IccMax）”与“轻度防浪涌档（5.5G + 稳降 40mV）”，遍历所有 Active Performance Cores 实施单调性削峰，斩断 1.50V+ 死亡瞬变电涌。
  - **OpenRevo 沙箱持久化与防蓝屏看门狗**：接入 `plugin_storage` 沙箱存储引擎独立持久化配置，档位激活自动防呆置灰，内置 30 秒不稳定自动安全回滚机制。
  - **极简瘦身与纯净环境指引**：彻底清退旧版无用驱动散包（体积暴降至 ~1MB），前台智能检测 XTU 底座就绪状态，配备官方 7.x 避坑下载指引并支持无需常驻 XTU 客户端的纯净运行模式。

### 🎮 游戏 OSD 原生化 (Phase 2: Native Slint OSD Integration)
- **Multi-call 单二进制伴生架构 (Zero Secondary Exe Distribution)**：
  - 采用业界成熟的 Multi-call 架构（类似 busybox/git），主程序 `open-revo.exe` 启动时自调用 `--osd-companion` 拉起专属 Slint 独立进程，**对外分发严格保持单个 `open-revo.exe` 便携文件**。
  - **匿名管道 (Anonymous Stdin Pipe) 0ms 零权限损耗通信**：彻底规避 Windows 命名管道 UAC 权限隔离 (`ACCESS_DENIED`)，父进程直接管道句柄直写，子进程从标准输入监听 JSON，父进程退出即刻优雅自杀，零孤儿进程残留。
  - **精准原生 HWND 捕获与硬件热键/开关全链路连通**：
    - 精确过滤 winit 0x0 内部辅助消息窗口，原生 DWM 透明置顶穿透与无焦点展示。
    - 进程初始化即刻同步配置清单，无须进设置即可自动按保存的位置与主题呈现。
    - 全面接驳物理 Q 键模式切换、Fn+1 强冷开关、Win 键锁、Fn 键锁以及触摸板开关，所有硬件动作 0ms 实时唤起 Slint 原生浮窗。
  - **全量键盘锁定键与外设开关 OSD 深度对齐**：
    - 彻底根除底层低级键盘钩子（`WH_KEYBOARD_LL`）中因异步 35ms 线程调用 `GetKeyState` 导致的线程局部性死锁与状态覆盖故障。
    - 改用硬件前态瞬时取反结合 180ms 时间戳防抖，消除 `WM_KEYUP` 丢失死锁风险，确保 Caps Lock、Num Lock、Scroll Lock 响应 100% 敏捷稳定。
    - 完整支持 Caps Lock、Num Lock、Scroll Lock、摄像头硬件遮蔽、麦克风静音、Wi-Fi、蓝牙、始终唤醒、键盘背光亮度及键盘自动休眠超时的全量原生 Slint 动画通知。


### 🏗️ 架构重构 (Phase 1: Architecture & Core Decoupling)
- **独立硬件调度微内核 (`openrevo-core`)**：
  - 彻底剥离 Tauri 及任何 GUI / Web 运行时依赖，定位为纯粹、高内聚、无头化的底层硬件控制中枢。
  - 支持编译为无依赖纯净 Rust `lib` 及标准 C-ABI `cdylib` 动态链接库，为第三方生态、CLI 命令行以及原生 Shell 提供标准化硬件底座。
- **跨平台通用硬件事件总线 (`CoreEventSink`)**：
  - 抽象平台无关的非阻塞异步事件派发机制，集中纳管物理模式切换按键（Q 键）、风扇强冷开关（Fn+1）、OSD 动态悬浮唤醒、按键锁状态变更及功耗计划同步。
  - 宿主端无缝实现 `TauriEventSink` 事件桥接，实现毫秒级事件透传与 100% 向后兼容。

### ⚡ 优化与下沉 (Changed & Refactored)
- **核心硬件资产与调度系统全量下沉至 `openrevo-core`**：
  - **HAL 抽象层**：多品牌机型自适应探测器（`platform_probe`）、统一驱动接口（`driver_impl` / `traits`）。
  - **设备驱动栈**：EC 读写交互桥、GPU NVAPI 桥接、ITE 键盘/灯带/神光同步驱动、BLE 蓝牙水冷机调控、Mulong/IP3/BLD 专有驱动管理器。
  - **系统级服务**：PPM 电源计划调度器、原厂服务互斥接管引擎（`service_mgr`）、Windows 自启动与后台任务管理、屏幕分辨率与高刷色彩配置。
  - **硬件状态开关矩阵**：独显直连/混合输出切换、触控板锁定、Fn 键逻辑反转、Logo 氛围灯、Win 键锁等硬件状态机全量解耦移入核心。
- **二进制体积极致精简与性能飞跃**：
  - 斩断 Tauri 过程宏在硬件数据结构上的单态化膨胀与冗余序列化蹦床，使 LLVM 跨 Crate 死代码消除（DCE）充分生效。
  - 宿主层 15 个 Tauri IPC 命令层保持完全兼容。

### 🛡️ 硬件与安全 (Security & Safety)
- **钥匙库安全隔离规范升级**：
  - 微内核启用独立的编译期代码生成器 `build.rs`，动态自愈加载 `config/ec_registry.json` 混淆常量字典，彻底封死裸 EC 物理地址硬编码风险。
  - 静态安全门禁持续在线，全量防御寄存器泄露与越权读写。

---

## [0.9.4] - 2026-10-29

### 🔋 电池限充架构跃迁与插件化 (Decoupled Charge Limit Architecture)
- **官方演示插件升级 (`battery-hardware-limit` v2.0.0)**：
  - 功能彻底由内核抽离为独立的 Tab 类型插件，最低宿主版本锁定要求 `0.9.4`。
  - **支持 1% ~ 100% 任意数值无级调节**：打破官方固化模式限制，支持 50% 极限防鼓包至 90% 准满电等多档位自由调节与数字微调。
  - **基于同方固件“脉冲触发存储法”**：通过 2.5 秒脉冲触发固件自动同步数值至 EC 电池供电存储区（`0x087F`），用完即还，关机、拔电源、重启均持久保持，无需任何常驻后台进程。
  - **彻底解决键盘映射错乱问题**：从内核移除每 2 秒死循环强写 `ADDR_PLATFORM_REAL_ID = 0x04` 的暴力 Watchdog，彻底消除游戏本机型（蛟龙、旷世等）因身份篡改导致的键盘错码与 Fn 键失常。
  - **集成多协议硬件实验室**：前台全开放总线协议切换（TongfangDirectEc / GenericAcpiWmi / BldWmiMailbox）与通道自检自查能力，支持一键导出机型参数清单。
- **主界面视觉净化**：
  - 剔除电源管理中长效模式、平衡模式、工作站模式卡片标题后打补丁拼接的 `(100%)`、`(80%)`、`(60%)` 绿字标签，还原纯净原厂 BIOS 模式语义。
  - 增强 `PluginTabHost` 全局通信桥接能力，全面贯通 `window.parent.__OPENREVO_BRIDGE__` 与 RPC 回调 `reqId` 派发。

---

<!-- 历史版本发布记录将归档于下方 -->
