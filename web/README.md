# YapSB 智能视图与文件预览

这是 Stuffbase Web 的可选宿主入口，不自动覆盖默认站点。它使用原版浏览器模块、标准 `model/query/get` 和可选 `saved`，不接管查询，不改领域模型。生产站点的版本锁、认证、静态白名单和发布授权仍遵循项目 README。

## 维护原则

**让浏览器处理交互和资源加载，让数据库执行查询，让受信的服务器守住访问边界。** 有目的地址用 `a[href]`，折叠、弹层和表单用原生控件，样式与系统偏好交给 CSS。浏览器前进、后退就是查询路径；不内置私人视图。优先让媒体元素通过标准 HTTP 取资源，下载用真实链接，不用脚本搬运整份音视频。只在缺少原生能力或有明确约束时使用脚本，例如离线文件摘要核验、保留日期精度、纯文本检查和受限 PDF 绘制。

不要把任意原件键、文件路径或凭据拼进 URL。是否能读取取决于每次请求的认证和当前实体的直接引用，不取决于缩略图缓存、文件扩展名或按钮是否可见。修改后用合成库在 WebKit 和 Chromium 检查长按或新标签、后退重放、键盘焦点、媒体请求与拒绝访问行为。

## 试用

从 YapSB 项目根执行。`STUFFBASE_WEB` 指向锁定的 Stuffbase Web 0.5.2 仓库（默认为同级 `../stuffbase-web`）。需要 Node 22+、Playwright Core、Chromium 及可用的 YapSB 0.6.5 程序。

```sh
node --test web/*.test.mjs
YAPSB_BIN=/path/to/yapsb BROWSER_EXE=/path/to/chromium node web/explorer.mjs
```

测试自动创建私有临时库和独立书签目录，只导入合成样例；由 Playwright 拦截并提供静态资源，验证桌面、手机、普通投影回退、保存重放和混合内容顺序。可用 `SCREEN_DIR` 指定已存在的截图目录。若要手动检查界面，用 `PREVIEW=1` 在有图形会话的机器上运行同一命令，在打开的窗口内试用，关掉标签页后退出。

仅生成静态入口可用 `node web/assemble.mjs NEW_STATIC_DIRECTORY`。目标目录必须不存在，生成的 HTML 只启动 `yapsb/entry.js`，不同时运行默认入口。静态资源本身不含服务或任何数据；不要将源码、工作区或原件目录作为站点根。发布时应从干净的锁定 Web 提交组装，不能混用不同版本的静态模块。

## 操作

- **按署名和时间浏览**：选择「文章」等记录类型，在「分组」中加入「署名」和「时间」，再到「字段 → 集合 → 集合展示」选「署名 · 时间 · 数量」。点进一组，署名转为筛选条件，集合列表自动只显示时间范围与数量；若已不需要继续聚类，直接显示记录。仍在分组中的空署名显示为 `—`。需要支持声明式集合模板的新版 Stuffbase Web；`GROUP_VIEW_TEST=1` 运行合成下钻及保存重放测试。
- **命名查询只有一个来源**：`/api/saved` 对应的独立保存库。没有写死的入口、启动时写入或自动恢复的默认查询。空保存库仍可自由查询。插件提供组件和字段需求，不规定查询名称、范围、排序和分组；运行时不根据名称决定展示。测试夹具只用于合成演练，不进入网站包。
- **组合会话视图**：在类型中选 `ChatMessage`，按 `ChatMessage.group` 分组，集合可按记录数降序、记录按组内 `position` 升序。用「会话 · 消息数」展示集合；展开会话字段后还可以把关联项展示设为「会话名称或成员」。消息在「字段 → 记录 → 记录展示」里选「消息气泡」。展开 `sender` 换身份名称或普通字段；展开 `parts` 可选纵向列表或网格。按「应用」才提交草稿。不要将不同会话的 `position` 当全局时间。
- `parts` 决定内容顺序。另有 Writing、File、FileCollection 三个显式子类展开。各自预览 12 项，不请求每条消息的详情；可在字段面板调整预览数。即使同一文字出现两次，也会显示两次。点击关联编号进入原生详情。
- 「文章」用 Markdown 常用子集显示正文，支持表格、代码、强调、链接和引用。`entity:` 走浏览器导航；`blob:` 提供点击预览，不自动下载；外部图片和原始 HTML 不执行，不支持的排版请对照原始字段。「文件」展示扩展名和标题，「整组文件」详情保留每项真实位置，含稀疏和负位置。扩展名不代表已验证的媒体类型。
- 星标需要启用标准保存能力。带 `savedPresentation` 的新版服务保存完整视图；旧版仍可用完整 URL 重放，星标只保存查询和布局。视图 URL 含查询文本，不公开分享。此示例不自动切换 Cargo 依赖或锁定 Web 版本。

## 文件预览

文件卡片、聊天里的文件、单文件详情、集合成员、正文 `blob:`（含图片）及来源的 `original` 都能单独打开。也可在普通 File 查询中仅选 `File.blob`，把它的展示方式设为「文件预览」。来源原件可能是原信而不是附件，不与 `File.blob` 互相替代。用左右键或「上一项 / 下一项」切换集合成员，Esc 返回；不会更改原查询、地址或所选字段。

### 原件从哪里来

1. **静态示例默认使用本地文件选择器。** 只选择当前一份文件。扩展名须与完整键匹配，文件名可保留原名。浏览器在本机核验 SHA-256，再交给查看器；不上传、不列目录、不存权限。需要 HTTPS 或本机安全上下文。可用 `LOCAL_PICKER=1` 跑浏览器测试验证不匹配、重试及正确文件。
2. **合成演练**由 `web/explorer.mjs` 单独注入受限 Playwright 绑定，仅允许测试页面主框架读取本轮 `put` 的合成键，固定临时工作区调用 `yapsb -C TEMP cat KEY`。不增加 HTTP 路由，也不把此绑定打包进普通静态示例。不得用它指向真实工作区。
3. **独立原件网关**是显式开启的模式，见下文。定制宿主也可在受信任入口调用 `mount({readOriginal, extraViewers})`。`readOriginal(key,{id,signal,maxBytes,deny})` 须在获授权的范围内按完整键交付一个 `Blob`，先控制读取大小和时间，响应取消；不能用前端传来的路径、地址或摘要代替授权。浏览器仍会核对字节。

### 独立原件网关

只有确认站点所有获准用户可以读取库中直接引用的原件（**包括 `Source.original`**）后，才用 `node web/assemble.mjs --gateway NEW_STATIC_DIRECTORY`。这会把登录后的同源 `POST /preview` 适配器加入入口。完整键、正整数实体 ID 字符串及 `maxBytes` 仅在请求体中传送，不进入 URL。格式选择是客户端策略，**不是**授权边界；获授权用户可以读取该实体引用的任意格式原件，上限 32 MiB。

- `yapsb -C DIR preview-scgi` 每次从标准输入处理一个 SCGI 请求并将响应写到标准输出，不监听端口。建议用进程管理器在网关独占的私有 Unix socket 上按连接启动（`Accept=yes`，标准输入输出均为 socket）。限制并发、内存、临时空间、总运行时间和子进程；禁止核心转储和请求日志。只读挂载所需的程序、配置、工作库及原件读取凭据，使用受信任的 `PATH` 和最小权限，远端读取应使用独立只读凭据。普通 `serve` 保持网络隔离。
- **先认证再转发。** 只接受对应 HTTPS 站点的同源、无查询串的 POST，并校验 Host、Origin、`Sec-Fetch-Site: same-origin`、`Content-Type: application/json`、`X-Stuffbase-Action: preview`。限制正文 1024 字节。禁用缓存、磁盘缓冲、上游重试及错误详情，不向进程传递登录信息。禁止将 SCGI 端口或 socket 暴露给用户。静态站点需允许同源模块、同源 Worker、`img-src` 和 `media-src` 的 `blob:`，不要允许 HTML 原件执行。
- SCGI 头必须恰好是首项 `CONTENT_LENGTH` 和 `SCGI=1`、`REQUEST_METHOD=POST`、`CONTENT_TYPE=application/json`、`PREVIEW_ACTION=preview`。Nginx 自动生成长度，须关闭 `scgi_pass_request_headers`，其余四项分别传协议标记和已验证的原始请求值，不加载通用参数表。
- 请求体为 `{"id":"3","key":"完整原件键","maxBytes":1048576}`。进程只读该实体，以领域模型识别文件、成员、正文和来源的直接引用；不沿链接代查、不接受普通标签或未引用的仓库键。读取前检查大小，交付前核对精确长度及 SHA-256，成功返回 `application/octet-stream`；失败不交付原件或泄露存储诊断。工作库缺失时绝不自动恢复。更换库或撤销授权时先停用预览并排空在途请求。

`GATEWAY_TEST=1` 可在合成浏览器测试中验证 HTTP 适配器；该测试拦截浏览器请求，不代替部署前对独立 SCGI 进程及实际认证网关的验收。无远程授权时保留本地选择器模式。

### 并发与排队

单请求模式仍接收已连接的 SCGI 流。Linux 下原生画廊建议用 `yapsb -C DIR preview-scgi --workers 4`：`--workers` 接受 1–8，标准输入必须是管理器传入的具名 Unix 监听套接字，不监听 TCP。每个工作线程只接受一个连接并等待单次预览子进程结束；其余连接留在内核队列里。子进程由 `/usr/bin/timeout` 限时 25 秒，超时后再给 1 秒退出，服务停止时必须同时终止整个进程组。

使用 systemd 时，socket 设 `Accept=no`，`Backlog` 至少容纳一整页的请求，例如 128；只允许认证网关连接。使用配套的非模板 service，设 `StandardInput=socket`、`StandardOutput=null`、`StandardError=null`、`KillMode=control-group`，保留只读挂载和私有缓存。不要让服务级运行时长限制终止常驻父进程。按并发数限制整组内存和进程数；网关读取超时应计入排队时间。部署时先停止旧 socket 并排空请求，不能只修改模板服务或直接提高单次连接上限。

### 原生媒体和附件（显式启用）

使用配套的 Stuffbase Web、YapSB 和支持以下路由的认证网关。**旧版只有 POST 的网关不要启用此选项。** 发布时须核对上游版本锁并单独确认网关、原件读取、缩略图生成与站点切换。`--gateway` 保持原有 POST 能力；`--native-media` 只增加以下可定位资源的原生访问：

```sh
node web/assemble.mjs --gateway --thumbnails --native-media NEW_STATIC_DIRECTORY
YAPSB_BIN=/path/to/test-yapsb BROWSER_EXE=/path/to/chromium node web/native.test-browser.mjs
ENGINE=webkit YAPSB_BIN=/path/to/test-yapsb WEBKIT_EXE=/path/to/pw_run.sh node web/native.test-browser.mjs
```

| 同源 GET / HEAD | 解析范围 |
| --- | --- |
| `/media/{id}/file/{action}` | 当前 `File.blob` |
| `/media/{id}/entry/{position}/{action}` | 当前 `FileCollection` 的直接成员，普通列表从 0 开始，稀疏列表用真实位置（可为负） |

`id` 是正十进制实体编号；位置和编号都用规范整数串。地址表示**当前槽位而非不可变快照**。更换库时须隔离授权域并关闭旧页面。地址不含原件键、标题、工作区、存储地址、凭据或查询串。根据动作分别处理：

- `thumbnail` 返回受限的 JPEG。启用 `--thumbnails` 时使用 `img loading="lazy"`，只装配 `thumbnail.css`，不装配手写队列。浏览器可能提前加载临近视口的衍生图；失败不自动改取原件。远端流量授权和服务端缓存要求同下。若不允许提前读取，不使用这个组合。
- `view` 只内联许可的图片、音视频，先核对格式签名和图片尺寸。由浏览器负责解码、播放和分段请求。文本与 PDF、正文 `blob:` 和来源 `original` 继续走 POST 验证；本地选择器不变。
- `download` 只返回 `application/octet-stream` 和 `Content-Disposition: attachment`。使用普通链接而不添加 `download` 属性：实测 WebKit 26 用该属性时下载请求可能缺少 `Sec-Fetch-Site`，不能为此放宽网关限制。禁止把 HTML、SVG、任意附件当同源页面打开。

**网关边界。** 服务不提供登录。对三个动作及 HEAD、Range 逐请求使用与站点相同的身份认证，并验证 HTTPS Host、`Sec-Fetch-Site: same-origin`、若存在则同源的 Origin。只收 GET / HEAD，拒绝请求体、其他方法和查询串。禁止记录资源地址、缓存响应、缓冲到磁盘、自动重试和转发凭据。仅给私有预览进程转送 SCGI；`serve` 仍然只提供数据 API。资源响应保留 `private, no-store`、`nosniff`、`Cross-Origin-Resource-Policy: same-origin`，加 `Content-Security-Policy: default-src 'none'; sandbox`。站点自身的 `img-src`、`media-src` 同时允许 `'self'` 和 `blob:`。拒绝时返回 401/403 而不是登录页；元素加载失败后客户端通过同一认证域的 `/api/model` 复核访问。

Nginx 只在已完成上述校验的资源 location 内使用下列 SCGI 参数，不能加载通用参数表。自动首项 `CONTENT_LENGTH=0` 不要重复发送。`$media_range` 在 `http` 层用 `map $http_if_range $media_range { default ''; '' $http_range; }` 定义（没有验证器时忽略带 `If-Range` 的范围）。

```nginx
scgi_pass_request_headers off;
scgi_pass_request_body off;
scgi_param SCGI 1;
scgi_param REQUEST_METHOD $request_method;
scgi_param REQUEST_URI $request_uri;
scgi_param MEDIA_ACTION native;
scgi_param HTTP_RANGE $media_range if_not_empty;
scgi_buffering off;
scgi_cache off;
scgi_next_upstream off;
```

GET 支持单个字节范围，返回 206 或 416；多段范围或未知单位按完整响应处理，HEAD 不发正文。**分段只减少浏览器传输量。** 在没有可信的分块完整性证明时，原件 HEAD 和每次 Range 仍须在服务端完整读取并核验 SHA-256，单件上限 32 MiB。上线前用合成库实测并发和队列容量，限制网关与进程负载；不要假定原来为脚本限流设计的连接上限能承受浏览器并发。回退时先切回 POST 版站点，再撤下媒体路由。

### 文件画廊与懒加载（显式启用）

普通文件列表、聊天、来源和正文保持原样，**不会为了生成缩略图而预取原件**。启用后在 File 的「字段」里选择「媒体卡片」，或将 `File.blob` 设为「媒体缩略图」，再切换到网格。集合详情用「显示缩略图」切换。网格仍来自普通 File 查询：自动选标题和原件键，非媒体文件显示扩展名，不改变命中范围。如需限制格式，对 `File.blob` 用「后缀为任一」（`suffixAny`），例如 `.png,.webp`。匹配完整键末尾而不是标题，大小写敏感，扩展名不证明文件实际类型。视频只显示首帧与播放标记，音频显示前 60 秒内的波形，PDF 显示首页；点击才进入完整查看器。

1. **先确认远端原件读取和本机缓存授权。** 打开或重放带缩略图的视图时，浏览器会自动向同一认证网关请求小图。未命中时，YapSB 服务端需读取一次完整原件（最大 32 MiB），核验摘要后生成最长边不超过 480 像素、最多 256 KiB 的 JPEG。浏览器不拉取原件来制图。仅旧 POST 模式保证按可见性调度并在离屏时取消客户端读取，已在执行的单次进程可能继续完成生成。
2. 给独立的 `preview-scgi` 进程设置 `YAPSB_THUMBNAIL_CACHE` 为**预先创建**的 0700 可写私有绝对目录，不使用符号链接；不得与工作区、原件仓库、站点或保存查询目录重叠。按授权范围隔离。系统服务可使用 `CacheDirectory` / `CacheDirectoryMode=0700` 配合严格只读挂载；不要给 `serve` 写权限。目录不配置时禁用生成。解码需要 Linux 下 `/usr/bin/ffmpeg`（含 fd 协议）、`pdftoppm`、`timeout`、`prlimit`；限制临时空间、内存、任务和整个进程的运行时间。保持这些解码器受信任并及时更新。
3. 指定 `STUFFBASE_WEB` 指向锁定的 Stuffbase Web 源码，执行 `node web/assemble.mjs --gateway --thumbnails NEW_STATIC_DIRECTORY`，POST 版静态白名单加入 `thumbnail.js` 和 `thumbnail.css`。PDF 完整预览另需下述 PDF.js。不要把缓存目录配成静态站点。关闭功能时恢复原 `--gateway` 入口并取消进程的缓存目录配置。
4. 未启用原生资源时，使用 `POST /preview`，原有字段另加 `variant:"thumbnail"` 和固定 `maxBytes:262144`（指输出上限）。两种模式均先检查实体的直接引用，包括命中缓存时。只返回 JPEG。服务器按库、存储目标、完整 `hash.ext` 和生成版本区分；同一原件被不同记录引用可共用已生成的小图。缓存分成 256 个桶，每桶 16 个固定槽，最多 4096 张（约 1 GiB 的图像上限，另计头部和临时空间）。桶锁合并并发生成，碰撞替换时核对完整缓存键，文件原子发布。缓存命中不复核仓库实物，不能代替原件核验。衍生图本身也属于敏感资料；仅在停用并排空预览进程后按授权独立清理，不属于业务库、原件同步或备份。

合成验收：`cargo test --locked --bin yapsb --test preview -- --include-ignored`，以及 `THUMBNAIL_TEST=1 YAPSB_BIN=/path/to/new-yapsb BROWSER_EXE=/path/to/chromium node web/explorer.mjs`。后者通过临时库实际调用 `preview-scgi` 生成缩略图，测试滚动、释放与手动打开，非正式站点验收。

### 格式及可选组件

- UTF-8 文本、代码、Markdown 文件和 JSON 按纯文本展示，上限 1 MiB。JPEG、PNG、GIF、WebP 支持缩放和适应；常见音视频用浏览器原生控制条，不自动播放。一般预览上限 32 MiB，图片最多 4000 万像素。格式不支持时不读取，不提供自动下载或外部查看链接。
- PDF 为可选的离线组件。把 `PDFJS_DIST` 指向审核过的 `pdfjs-dist@6.5.438` 包根再执行组装或浏览器测试，例如 `PDFJS_DIST=/path/to/node_modules/pdfjs-dist node web/assemble.mjs NEW_STATIC_DIRECTORY`。组装只复制该版本的两个 legacy 模块和许可证，不联网安装。静态宿主需用 JS MIME 提供 `.mjs`，允许同源 Worker。PDF 仅绘制当前页；加密文档、特殊字库或需要额外解码资源的内容可能不支持。未配置该变量时不注册 PDF，不影响其他预览。
- 浏览器测试会生成临时 PNG、WAV、文本和稀疏集合；设置上述变量会增加双页 PDF 测试，`FFMPEG_BIN=/path/to/ffmpeg` 会增加 WebM 短片。所有演练材料均为合成数据。
