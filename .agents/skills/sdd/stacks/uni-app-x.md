---
status: active
last_updated: 2026-12-18
---

# 栈适配层：uni-app x（uvue / UTS，目标微信小程序）

> **适配对象**：[`../references/frontend-conventions.md`](../references/frontend-conventions.md)（全册——uni-app x 分栈下的形态替换）+ [`../references/SPECIFICATION.md` §13.1](../references/SPECIFICATION.md#131-测试分层)（测试通道落地形态）+ [`../references/naming-conventions.md` §10](../references/naming-conventions.md)（页面注册与路径语义的形态替换）+ [`../references/i18n-conventions.md` §5 / §8](../references/i18n-conventions.md)（语言切换三层的形态替换）
> **规范语言**：BCP 14（RFC 2119/8174）
> **本层职责**：uni-app x（`.uvue` 页面 + UTS 脚本 + HBuilderX 内置编译链，小程序端目标 = 微信）的生态细则。**MUST NOT 写项目路径、包名、appid、密钥名**（属项目 overlay）；**MUST NOT 复制 references 条款正文**（违反 SSOT，改为链接）；**MUST NOT 把微信小程序 skyline 原生栈（[`wechat-miniprogram-skyline.md`](./wechat-miniprogram-skyline.md)）的条款当作本栈依据**——两栈编译链、渲染层与组件框架均不同。

## 0. Agent 执行协议

1. **Trigger**：项目使用 uni-app x（uvue / uts），且命中 frontend-conventions、[SPECIFICATION §13.1](../references/SPECIFICATION.md#131-测试分层)、naming-conventions §10 或 i18n-conventions §5 / §8 时，MUST 一并加载本文。
2. **Load**：只读命中节；MUST NOT 预读全文。
3. **Apply**：职责边界与硬要求以 `references/` 为准，本文只覆盖 uni-app x / HBuilderX 编译链 / 微信小程序目标的具体形态；路径、命令、appid、域名以项目 overlay 为准。
4. **Conflict / Stop**：本文与 `references/` 原则冲突时，MUST 以 `references/` 为准并报告本文需修订；编译产物 / 真机行为与本文冲突时，MUST 以实现为事实并停止报告。uni-app x 编译链随 HBuilderX 演进，本文带日期的实证结论跨 HBuilderX / 基础库版本 MUST 复核后再依赖。
5. **Output**：交付说明 MUST 点名依据的适配节号与跑过的门禁（真编译 / 单元 / 静态护栏）。
6. **MUST NOT**：MUST NOT 把本文条款当作 uni-app（vue2 / vue3 非-x）或 skyline 原生小程序的依据；MUST NOT 把本文条款当作 App 端（Android / iOS / 鸿蒙原生渲染）的依据——App 端条款在本文只登记已实证小节，未实证面 MUST 项目先行 POC。

---

## 1. 本栈采纳的结论

对应 [frontend-conventions §1](../references/frontend-conventions.md#1-采纳的结论)。下表只记**本栈做出的选择**：

| 主题 | 本栈采纳 |
| --- | --- |
| 语言与页面 | 页面 = `.uvue`（Vue 3 `<script setup>` 组合式强制，选项式 `export default {}` 禁入）；共享逻辑 = `.uts` / `.ts`（小程序端 UTS 编译为 JS；`vapor-default-script-lang: ts` 时工程脚本语言取 ts） |
| 渲染 | 小程序端 = WebView 渲染 + VDOM 编译路径（非 skyline；skyline 在 uni-app x 小程序端为官方实验阶段，默认不启用）；`manifest.json` `uni-app-x.vapor: true` 强制启用 |
| 页面注册 | 无文件路由——`pages.json` 声明式注册（替换 naming-conventions §10.1 的 route 文件树）；页面间参数经 `onLoad(query)`，无 URL 语义（naming §10.2 / §10.3 的「路径稳定映射」意图保留为页面 path 稳定纪律） |
| 编译链 | 编译器随 HBuilderX 分发，**MUST NOT 入包管理器 workspace**（工程保持编译链零 npm 依赖）；自定义 vite 配置属例外通道，见 §3.4 |
| 状态管理 | 页内 = 组合式 `ref` / `computed`；跨页单源 = `core/` 纯模块（函数 + 显式存储 API 调用），不引入全局组件树 Provider（frontend-conventions §3 的 Provider 顺序为 Web 形态，替换） |
| i18n | 默认单语言（中文）单包，不引入 i18n 框架；多语言需求出现时按 §8 裁决形态，MUST NOT 事前架层（i18n-conventions §5 的三层同步为 react 形态，替换） |

### 1.1 官方文档

外部依据 MUST 只采用官方文档：

- uni-app x：[uni-app x 文档站](https://doc.dcloud.net.cn/uni-app-x/)（uvue 组件 / CSS 子集 / 组合式 API / 条件编译）
- UTS 语法与差异：[UTS 语言介绍](https://doc.dcloud.net.cn/uni-app-x/uts/)
- HBuilderX cli：[cli 文档](https://hx.dcloud.net.cn/cli/README)（`launch` / `publish` / `project` / `user` / `cache`）
- 微信小程序目标：[uni-app 文档 · 运行到小程序模拟器](https://uniapp.dcloud.net.cn/tutorial/run/runmp.html) 与 [微信开放文档 · 小程序基础](https://developers.weixin.qq.com/miniprogram/dev/framework/)
- 位置隐私接口声明：[微信开放文档 · requiredPrivateInfos](https://developers.weixin.qq.com/miniprogram/dev/framework/release/private-info.html)

---

## 2. 工具链与编译通道形态（对应 [SPECIFICATION §13.1](../references/SPECIFICATION.md#131-测试分层)）

本栈编译只有一条真相通道 = HBuilderX（macOS / Windows，无 Linux）。命令与安装路径属项目 overlay，本文只登记通道形态与判据：

- **编译通道（mp-weixin）**：`launch mp-weixin --compile true` = 仅编译产物到 `unpackage/dist/dev/mp-weixin`（不拉起模拟器）；发行构建 = `publish mp-weixin`（`upload false` 时仅本地构建到 `unpackage/dist/build/mp-weixin`）。**编译成功判据 = 产物 `app.json` mtime 新鲜 + 日志「编译成功」，MUST NOT 以退出码判成功**——cli 在未登录发行、导入路径不可监听等场景会 rc=0 且零产出（2026-11 实证，两处判例：未登录发行零产出；UNC 路径 chokidar `EISDIR` 崩溃仍 rc=0）。
- **蒸汽模式（vapor）编译链随 HBuilderX 分发，工程 MUST 保持 HBuilderX 为最新正式版**（uni-app x 使用最新版蒸汽模式）；manifest 固定 `uni-app-x.vapor: true` + `vapor-render-target: bytecode` + `styleIsolationVersion: "2"`，MUST NOT 回退关闭（2026-12-14 实证：5.39.2026120809 = 当时最新正式版，alpha 通道最新仅 5.38-alpha）。
- **cli 是 HBuilderX 进程的瘦客户端**：会拉起 / 附着 HBuilderX 应用进程，非严格 headless；`--ui` 缺省 false 不弹界面。
- **dev（非 compile-only）launch 会遗留 vite watch 常驻进程**（`uni.js -p mp-weixin`），验证完 MUST 停止；残留 watch 会按文件事件把旧模块输出重发进干净产物（2026-11 实证「watch 毒化」判例）——编译验证前 MUST 检查并清理残留 watch 进程，产物异常时整目录删除后重编。
- **微信开发者工具导入产物目录而非工程根**；工具编译缓存可能出现「缓存体旧、mtime 新」且重启不恢复（2026-11 实证）——重编译前序 = 工具退出（或清理编译缓存）→ HBuilderX 编译 → 工具开自动化端口。
- **manifest.json 改动 MUST 整包重编**：增量编译只重建页面 JS，不随 manifest 重生成产物 `app.json`（位置隐私声明等配置不进产物）。
- **`unpackage/` MUST NOT 入库**（产物目录）；`.gitignore` 登记 + 仓内格式化 / 扫描面排除。
- 真机通道 = 微信开发者工具「预览 / 体验版」二维码人工签收（上传需 appid + 上传私钥，属项目 overlay）；**开发者工具模拟器与真机存在行为差**，命中测试 / 事件派发 / 原生层合成类缺陷时判定 MUST 以真机为准，模拟器通过不构成证据（同 skyline 栈 §2 口径）。

---

## 3. 工程与语言形态（对应 [frontend-conventions §1 / §3 / §4](../references/frontend-conventions.md#1-采纳的结论)）

### 3.1 UTS 语言纪律（编译器不拦的坑，违者运行时炸）

- 对象字面量 MUST 具名 type + `as` 断言；`??` 可空需三元收窄；判空用 `== null`（UTS 侧 `undefined` 不存在，可空惯用 `| null`）；`unknown` 类型不支持（→ `any`）。
- **TDZ（use-before-declaration）两种形态，编译器均不拦、运行时才炸**：① 函数局部 `const` MUST NOT 与顶层 `ref` / `computed` 同名——运行时 ReferenceError；② `type X = {…}` 字面量类型编译为运行时类并占其源位置——模块顶层 `new X()` MUST 写在该 type 声明之后（2026-12 实证：type 声明置于文件末尾，页面首屏白屏）。
- 微信专属 API（`wx.*`、`uni.getAccountInfoSync` 等）MUST 以条件编译 `#ifdef MP-WEIXIN` 包裹；仅 APP 端的能力 MUST 显式 `#ifdef APP`，MUST NOT 依赖摇树剥离。
- `pages.json` 允许且仅允许 uni 条件编译注释（`// #ifdef/#ifndef/#endif`）；条件块 MUST NOT 置于数组收尾位（注释剥离后悬挂逗号 = 严格 JSON 解析失败）；`"uni-app-x": {}` 节点 MUST NOT 删除。
- `manifest.json` 纯 JSON，MUST NOT 写注释。
- 页面 / 组件目录下 MUST NOT 放与 `.uvue` 同名的 `.uts` 文件（编译产物冲突）；`core/*.ts` 与 `*.page.uts` MUST NOT 从 `.uvue` 引入（含 `import type`）——uni 编译器会把引入者当作该组件的 script 源、整组件被顶替（编译零 error、运行时 `Component is not found`，2026-11 实证）；跨文件共享类型落纯 `.ts`。

### 3.2 vapor 模板约束

`uni-app-x.vapor: true` 下（编译器不拦的坑；条目 MUST 经渲染实证——本层 2026-12-14 曾登记一条未经验证的 `content-box` 修法，当日即被判例推翻，见 4·5）：

1. `<text>` 只能含单文本节点——混合内容拆 wrap 行容器 + 平级 text 片段。
2. `v-for` 可空字段源 MUST `?? []`（VDOM 静默、vapor 运行时 TypeError）。
3. CSS 仅类选择器族安全（含链式复合类 `.a.b`、同类后代链 `.a .b`——后者 2026-12-14 于微信目标实证可绘制）；标签 / 伪类选择器禁用。
4. 小程序端 vapor 渲染实测：自定义组件根盒以外的 `position: absolute` 子级不绘制（布局与计算样式均正常、仅不渲染；fixed 子级不受影响）——**组件内浮层（Tab 栏 / 气泡等）MUST `position: fixed` + z 取项目层级表**，不得 absolute 挂靠小尺寸根盒（2026-12-14 实证，`y-tabbar` / `y-info-tip` 判例）。
5. **状态栏垫高 MUST 用独立 spacer view**（`height = statusBarHeight` 的空 view）——vapor 基础样式把 view 重置为 `box-sizing: border-box`，源码里写 `box-sizing: content-box` **覆盖不生效**：「`padding-top: 状态栏` + 固定 `height`」的头部，行高被 padding 吃掉、内容盒塌成 0 高，导航行溢进状态栏区被胶囊压住（2026-12-14 实证，`y-navbar` 判例；同页用 spacer view 的品牌行无此问题）。自定义导航行的行高与右侧留白 MUST 取胶囊矩形 API 实测（`getMenuButtonBoundingClientRect`：行高 = 胶囊高 + 上下留白对称，右距 = 屏宽 − 胶囊 left + 胶囊右留白），MUST NOT 写死——写死的行高不保证与胶囊同行。非微信端或 API 不可用时回落固定行高。
6. **0×0 锚点盒会裁掉全部子级**：以 `width: 0; height: 0` 的 view 做定位锚点、子级 absolute 溢出——子级**布局矩形与计算样式全部正常、就是不绘制**（view 默认裁剪溢出）。辐射状 / 弧上落点 MUST 用铺满的定位容器 + 子级 `left: 50%` + `margin` / `bottom` 的 px 偏移（2026-12-14 实证，Tab 中央枢纽判例）。
7. **定位与 transform MUST NOT 用 `calc(百分比 + rpx)`**：`transform: translate(calc(-50% + 216rpx), calc(-50% - 88rpx))` 在 vapor 下算错，元素落点塌成一条线（2026-12-14 实证：应落在 (±82, −82) / (0, −116) 的三枚钮实落 (±82, 0) / (0, −42)）。几何 MUST 在脚本里换算成 px（`rpx 值 × windowWidth / 750`）经行内样式给出；居中只用纯百分比的 `translate(-50%, -50%)`。
8. **`:style` 传给自定义组件不并入其根节点**（组件根为内置节点时同样丢失）——旋转 / 位移等行内变换 MUST 落在组件外的包裹 view 上（2026-12-14 实证：`:style="transform: rotate(45deg)"` 传给图标组件静默无效）。
9. **`v-if` 块内读取的状态变化不触发重渲染**：编译器按 `v-if` 的条件缓存整块（产物形如 `e({ a: cond }, cond ? { …块内读其它 ref… } : {})`），块内 ref 翻转后 DOM 不更新（2026-12-14 实证：`v-if="mounted"` 块内读展开态，遮罩出现、其余永远停在收起态）。展开 / 收起动画 MUST NOT 用 `v-if` 控制挂载再在块内读状态——浮层常驻树上，可见性走根节点行内样式（`visibility`），过渡态走类切换；`v-if` 条件 MUST 是块内读取的全部状态。
10. **Tab 根页切换 MUST `switchTab`，MUST NOT `reLaunch`**：`reLaunch` 关闭全部页面重建目标页，setup 重跑 = 每次点 Tab 整页重载（闪 loading + 重发首屏请求）。自绘 Tab 栏 MUST 在 `pages.json` 原生 `tabBar` 登记各 Tab 根页（原生栏只为换取页面实例保活），App `onLaunch` / `onShow` 调 `hideTabBar` 隐藏（非 Tab 页调用必失败，`fail` 须静默；隐藏态全局粘滞）。`switchTab` 同样关闭全部非 Tab 页，「栈清平」的返回语义不丢；`switchTab` 不带 query，需带参走 storage 转发。Tab 页因此保活——首屏请求 MUST 只在 setup 发一次，回页刷新走 `onShow` 静默重拉（成功才替换、不动 loading 态、回包时筛选已切或有请求在飞则丢弃）。

### 3.3 依赖生态

- 新增 npm 依赖 MUST 逐个真编译验证再入清单；插件生态优先 `uni_modules/`（easycom 自动注册）。
- 工程根一旦存在 `vite.config.{js,ts,mjs,mts}`，HBuilderX 择一加载它并**顶替整套 uni 编译器插件**——自定义 vite 配置时 MUST 自托管编译器套件（经 `createRequire(UNI_CLI_CONTEXT)` 解析编译器自带的 uni vite 插件，工程保持零 npm 依赖），否则产物退化为纯 vite 空壳、页面全不编译（2026-11 实证）。不需要自定义插件时 MUST NOT 创建该文件。

### 3.4 静态通道边界

- uni-app x 无 eslint / tsc 项目级插件——静态护栏 = 仓内统一 lint / format 工具的目录枚举（`.uvue` / `.uts` 是否入扫描面由项目 overlay 登记）+ 源面扫描脚本（见 §6）。
- 类型与编译校验归 HBuilderX（真编译是唯一类型闸）；UTS 转译**不做结构类型检查**——访问生成类型上不存在的字段静默 `undefined`、编译照过，读面字段以 proto / 契约为准，MUST 经自动化断言呈现。

---

## 4. 渲染与样式形态（对应 [frontend-conventions §5 / §7](../references/frontend-conventions.md#5-渲染层约束)）

- 页面级滚动用 scroll-view 承载（默认 flex 布局 + 框架样式重置）；全屏骨架 / 全局滚动为 Web 形态，替换为页内局部滚动。
- 样式只写类选择器族；**小程序端自定义组件样式隔离（isolated）**——页面样式进不到组件内部根节点，主题类 / 页面级样式经组件 prop 挂根节点**不生效**；主题 = 变量组挂在页面自己的容器节点上经 CSS 继承进入组件。
- 描边与作线用的边框 / 尺寸 MUST NOT 写 `1rpx`（机型偶发不渲染，下限 `2rpx`）；`letter-spacing` 等非描边用途除外。
- input 类控件默认高 1.4rem 且全局重置 `box-sizing: border-box`——竖向 padding 挤压内容区裁字；范式 = 显式高度 + 仅横向 padding。
- 动效只做 `transform` / `opacity`；按压 / 悬停 / 焦点三态反馈按 frontend-conventions §9/§10 的硬要求以本栈 class 切换落。
- 底部固定栏 MUST 承接底部安全区一次（`env(safe-area-inset-bottom)`），MUST NOT 双重 inset；有 Tab 栏的页滚动区底部留白避开 Tab 栏。

---

## 5. 远程数据形态（对应 [frontend-conventions §6](../references/frontend-conventions.md#6-远程数据约定)）

Connect-JSON unary 通道经 `uni.request` 落地（transport 分层硬要求不变；TanStack Query 为 Web 形态，替换为页面编排层 + `core/` 纯模块）：

- 生成物（`gen/*.ts`）唯一来源 = 契约生成链，MUST NOT 手改；业务运行时 MUST NOT import fixtures、MUST NOT 用 mock 冒充后端返回（frontend-conventions §6 硬要求）。
- 三类凭证端点由生成函数区分：`connectUnaryJson`（受保护，必带凭证）/ `connectOptionalAuthJson`（可选凭证公共读：有 token 携带、无 token 匿名、不触发登录引导）/ `postAnonymous`（匿名：登录 / 白名读）。请求头 = `Content-Type: application/json` + `Connect-Protocol-Version: 1`，URL = `<API_BASE>/<service>/<rpc>`。
- **错误只按 `reason` 分流**：业务细分取响应 `details` 内 `google.rpc.ErrorInfo` 的 `reason` / `domain` / `metadata`（proto 错误约定锚 = 项目契约的 §3「错误」节），MUST NOT 靠 message 文案判别；传输层码（`unauthenticated` / `network_error` 等）与业务 reason 同层返回给页面编排层。
- 枚举 wire 表 = `UTSJSONObject` 常量（键 SCREAMING_SNAKE、值 wire number）；响应侧归一函数把枚举名 / 数值统一为 number，未知枚举名容错归零值（MUST NOT 抛错）；请求侧传 wire number。
- proto3 JSON 的单值字段缺省显式 presence：未携带字段 = 序列化时键整体缺席；显式 `false` / 空串 / 0 = 键在场——「未携带 vs 显式值」的语义靠它表达，序列化函数 MUST 保持该区分（L1 用例锚）。
- API 基址 fail-closed：基址缺席时 MUST 拒发 + 可读错误，MUST NOT 拼相对 URL 发请求；staging / prod 域名 MUST NOT 入库（发布机本地真值文件 + 构建期注入，缺席即 fail-closed——形态详见项目 overlay）。

---

## 6. 测试通道形态（对应 [SPECIFICATION §13.1](../references/SPECIFICATION.md#131-测试分层)）

- **Level 1 单元**：`core/` 纯逻辑模块（决策单源 / 归一 / 序列化 / 错误解析 / 源面扫描）用 node 内建 test runner 直跑 TS（node ≥ 22 类型剥离；框架与命令属项目 overlay）。UI 组件不进 L1——页面逻辑外置到纯模块后测纯模块。
- **静态护栏**：源面扫描脚本 = 断言类纪律的机读防线（如：裸返回导航零命中、隐私接口调用面 ⊆ 声明清单、input 竖向 padding 零命中），以 `node --test` 挂 runner；产物档扫描（对产物 JSON / JS 断言）挂发行钩子。
- **编译通道**：§2 的 HBuilderX 真编译是唯一类型 / 模板闸，挂合并门前。
- **E2E**：微信开发者工具 `auto` 开自动化端口 + `miniprogram-automator`（测试工程 devDependency）驱动；逐页截图与关键交互断言。模拟器通过不构成真机证据（§2）。
- **自动化判读纪律**（2026-12-14 实证）：automator 的跨组件选择器（`>>>`）不可靠——返回根节点或计数错，对其 `tap()` 静默无效，MUST NOT 以「点了没反应」判定组件内交互有缺陷。组件内元素的布局取证走组件作用域：`getCurrentPages()[n].$vm.$children[i].$scope.createSelectorQuery()`（页面作用域的 `createSelectorQuery` 进不到自定义组件）；交互触发不了时，用临时自动触发代码验证渲染，验证后 MUST 撤除并重编。**「布局矩形正常但不绘制」= 被裁剪或层级压住，MUST NOT 再调几何**（§3.2·4 / ·6）。`reLaunch` 等导航与 automator 存在时序竞态，导航后 MUST 等待再取 `currentPage`。
- **开发者工具工具链墙**（2026-12 全量 UAT 实证）：以下各面在开发者工具档对 automator 恒不可达，MUST 在测试计划期直接归真机档——记受限、MUST NOT 记失败，MUST NOT 以 OS 级点击未响应判定交互缺陷。① vapor 自定义组件内的按钮（半屏弹层底部按钮 / 提交钮）：页面级 automator 口与 OS 级真实点击均多不派发；② toast 对 automator 不可见，瞬时反馈 MUST 以 OCR 连拍取证或归真机；③ `chooseMedia` / `chooseMessageFile` 对话框可开但应用侧回调不完成（选料 → 上传闭环不可达）；④ 输入类 `confirm` 事件不可派发，改经 `onLoad` 查询参数深链取证；⑤ `v-if` 链节点在编译产物带 `hidden` 属性、automator 元素查询跳过——渲染态断言取页面根元素 wxml 字符串，异步数据面以文本轮询等待。automator 会话结束后 MUST 在工具内「编译」冷启再开下一会话。
- 生成物新鲜度 = 契约仓生成链对拍门（protobuf-connectrpc 栈 §2 形态），前端改动交付前 MUST 跑。

---

## 7. 换栈映射判据

| 条款 | 性质 | 换栈时 |
| --- | --- | --- |
| 生成物唯一来源、禁 fixtures、禁 mock 冒充后端 | 硬要求 | **不变** |
| 三凭证通道划分与 `reason` 分流 | 硬要求 | **不变**（transport 载体随栈换） |
| presence 序列化「未携带 vs 显式值」 | 硬要求 | **不变**（序列化函数随栈换） |
| 枚举 wire 表 + 未知名容错归零 | 硬要求 | **不变** |
| DecimalString / datetime helper / Cursor→页码桥接 | 硬要求 | **不变**（helper 形态按栈语言落） |
| 四态（正常 / loading / Empty / 错误）、局部 pending、禁全屏 spinner | 硬要求 | **不变** |
| 半屏弹层禁承载多字段键盘表单、就近报错、结构化控件 | 硬要求 | **不变**（控件形态随栈换） |
| TanStack Query / route tree / Provider 树 / URL 语义 | 形态 | **替换**为 pages.json 注册 + onLoad query + `core/` 单源 + 页面编排 |
| 代码分割 / 路由级边界 | 形态 | **替换**为分包 `subPackages` |
| dayjs / react-i18next / antd token | 形态 | **替换**为栈内自写 helper / 单语言包 / scss+css 变量 token |
| 命令（tsc、cli 路径、automator 端口） | 形态 | **替换**为对应栈工具链；命令与路径属项目 overlay |

**硬要求 MUST 原样保留，只替换形态。** 新栈无法满足某条硬要求时，MUST 在项目 ADR 记录缺口与补偿手段，MUST NOT 默认它不重要。
