# YapSB · Yet Another Personal Stuffbase

YapSB 是用 Rust 编写的个人档案库。它把文件、文章、邮件和聊天记录组织成可查询的对象，保留每条记录的来源。结构化数据交给 [Stuffbase](https://github.com/stuffbase/stuffbase) 管理，原件存放在本地或 rclone 仓库。浏览界面直接使用 [Stuffbase Web](https://github.com/stuffbase/stuffbase-web)。

**代码公开，资料私有。** 示例使用虚构的「纸月剧场」数据。请把实际工作区、数据库、原件、迁移清单和连接配置放在源码目录之外。服务不内置登录，请勿直接暴露到公网。

**0.6.5 搭配 Stuffbase Web 0.5.2，优先使用浏览器原生能力。** 分组、分页、反向引用支持直接打开链接；手机面板使用原生对话框。受认证的网关可显式启用[原生媒体与附件](web/README.md#原生媒体和附件显式启用)，支持浏览器懒加载和单区间读取。默认不启用原件访问。旧 POST 入口和本地选择器仍可用；从 0.6.4 升级不需要迁移资料、原件或已保存的查询。

**0.6.4 只从标准保存库读取命名查询。** 移除了静态入口中的预设，不会自动创建、替换或删除书签。仍可自由选择类型、筛选、分组、排序和展示组件。需要持久导航时在受控网关内启用 `--saved-queries`，见[查询与展示](web/README.md)。多后缀筛选由 Stuffbase 0.5.1 提供，不改变业务模型。

**0.6.3 搭配 Stuffbase Web 0.5.0**，支持按当前分组维度自动调整展示，并增加可选的[文件画廊与懒加载](web/README.md#文件画廊与懒加载显式启用)。衍生图由独立预览进程按需生成，需显式启用私有缓存及原件读取授权。从 0.6.0–0.6.2 升级无须迁移业务数据；更新程序本身不会生成缩略图或执行清理。

**0.6.2 增加[原件引用查询与安全清理](docs/blobs.md)。** `refs` 查当前库，`gc` 默认只读盘点。`rm` 和 `gc --apply` 仅处理已核验无引用的完整键，要求显式工作区、独占窗口和独立备份。没有强制删除选项。没有改变模型或 Web 写入边界，从 0.6.1 更新 CLI 无须迁移。

**0.6.1 增加[智能视图与按需预览](web/README.md)，沿用 0.6.0 的模型和原件键。** 从 0.6.0 升级只需更新程序、静态资源及可选的独立预览服务，无须重导或同步业务库。仅保存视图会写入独立的保存目录。预览是额外的访问授权，默认不开启远端读取。

**0.6.0 把主帖和回复统一为 `Post`。** 每帖只记录直接回复了哪一帖。从任意一帖运行 `yapsb -C DIR thread ID` 可看完整讨论，包括其他分支。帖子、邮件和聊天消息直接引用 `Writing` 或文件，各自记录谁在何时传递了什么。用同一标签就能把策划稿、筹备邮件、聊天和现场照片查成一条[跨类型时间线](docs/tags.md)。

**0.5 及更早版本不能原地升级。** 0.3.x 库必须先按[身份](docs/identity.md)、[内容](docs/content.md)、[帖子](docs/post.md)指南逐版转换，需要各阶段匹配的可信程序；本版本不提供中间版本二进制。导入包仍是 v3，但旧包须按[新结构](docs/import.md)重新生成。已有 0.5 库须用匹配程序导出，按[帖子与回复迁移指南](docs/post.md)离线转换并回导对照。旧评论的 `contents` 必须只有一项，且是位置 0 的 `Writing` 链接；否则须停下与资料所有者讨论。普通 `push` 不会覆盖旧模型快照。若沿用原仓库，首次跨版本发布须另获授权、确认独占写入并保留回退点，按 `yapsb help guide post` 使用 `push --single-writer --upgrade-with "$YAPSB_05"` 让受信任的 0.5 CLI 验证原快照。

![合成示例：从文件查看来源和反向引用](docs/demo.png)

## 命令与离线手册

`yapsb help` 和 `yapsb --help` 列出命令与手册入口。帮助随二进制发布，不需要工作区、数据库或网络；输出可直接交给 `less`、`grep` 等工具。

```sh
yapsb help import                 # 同 yapsb import --help，只看参数
yapsb help guide                  # 列出随附指南
yapsb help guide tags             # 用标签跨类型组织资料，避免人为集合和索引稿
yapsb help guide import           # 导入规则、格式、重放和示例
yapsb help guide blobs            # 当前库引用、历史保护、只读盘点与备份恢复
yapsb help guide post             # 0.5 → 0.6 帖子与回复离线迁移
yapsb help guide content          # 历史步骤：0.4 → 0.5 内容与通信
yapsb help guide identity         # 历史步骤：0.3 → 0.4 身份与会话
yapsb help model                  # 实体、抽象父类和内联值索引
yapsb help model Writing          # 含继承自 Content、Record、Base 的字段
yapsb help model Writing.creator  # 按声明名 Record.creator 也可查
yapsb help model Record.tags      # 所有内容、帖子和通信共用的标签
yapsb help model Post.reply_to    # 直接父帖；主帖留空
yapsb help thread                 # 从任一帖查看完整线程
yapsb help model Member.role      # 群体中某个成员的角色
yapsb help model ChatMessage.position
yapsb help model 'Writing.content.record.base.sources[].original'
yapsb help guide model | less     # 完整字段参考
yapsb help practices              # 如何从实际资料选择实体和字段
```

[领域模型参考](docs/model.md) 解释字段含义和校验约束，[建模最佳实践](docs/practices.md) 说明取舍。类型名和字段名区分大小写。模型路径描述实体内部结构；v3 导入包把 `sources` 单独放在 `data` 外层。

## 唯一的模型声明

按主题、活动或用途组织资料时，用 `Record.tags` 的多个[标签](docs/tags.md)查询原始记录，按 `Record.created` 的已知精度排列。禁止为分类建立 `FileCollection` 或索引 `Writing`。不向原文添加 AI 撰写的正文、摘要或导航；原始对话中的助手发言与本人原话分别保留。疑似生成内容先核原件，无法完整替代或来源不明时先讨论，不擅自删改。

- [domain.rs](src/domain.rs) 声明 `Base.sources: Set<Source>`，以 `unique("Base.sources[].name", "Base.sources[].id")` 在所有子类之间约束同一来源键。`Source` 是内联值，不分配额外实体 ID。`Base` 是这个应用的真实父类，不是 Stuffbase 强加的虚拟根。
- `Writing`、`File`、`FileCollection` 继承 `Content`，标题在 `content.title`，标签在 `content.record.tags`。`Post`、`Email`、`ChatMessage` 直接继承 `Record`，标签在 `record.tags`。标签不会顺着引用传播。正文与通信是两条记录，各有自己的来源键。
- `Post` 与 `Email` 的 `body` 链接 `Writing`，`attachments` 直接链接任意内容。帖子至少有正文或一个附件，附件有序、可重复；邮件可以只存邮件头，附件去重、不保序。`ChatMessage.contents` 是非空的有序内容链接列表，可图文交错、重复。
- `Post.reply_to` 省略或为 `null` 表示主帖，否则链接直接父帖，禁止成环，不另存 `root`。普通回复反链只计直接回复。`thread ID` 返回根帖 ID 和全线程各帖的 ID、直接父帖及深度，父在子前，同一父帖的回复按数字 ID 升序，不是时间顺序。
- `Identity.members` 省略或为 `null` 表示原子身份，须有账号或名字；`[]` 或非空集合表示群体，可匿名。`Member` 记录身份和可选角色，允许同一身份兼任多个角色，群体可以嵌套但不能成环。同来源重放仅当双方都显式给出非 `null` 集合时才合并成员，`[]` 不清空历史，不能切换身份类别。
- 每条 `ChatMessage` 必须有 `group`（群体身份）和组内唯一的 `position`（来源 `i64` 位置加 `2^63`，左补零至 20 位的十进制字符串）。按组筛选再按位置升序读取。已知作者须是直接成员，回复不能跨组。
- `BlobId` 是 `Token`，值为小写 `SHA256.ext`，相对键为 `前两位/SHA256.ext`。`File`、`FileEntry`、`Source.original` 与 Markdown 中的 `blob:` 引用使用同一格式。不建原件实体、不猜扩展名、不查映射。`Writing.body` 是非空白 Markdown，存为 `Text`；允许有上下文意义的 `entity:` 引用，导入可用 `file:` 定位原件。保留原文和已有链接，不建议为分类向正文追加导航。
- [领域校验](src/validation.rs) 和 [Markdown 解析](src/markdown.rs) 用于导入、编辑或显式维护。普通服务只需 `SB::open_readonly(path, &MODEL)` 和 `sb.read_api().respond(req)`，不经过业务解码或检查。标准 API 的字段、查询能力、对象和样本都来自同一份模型。文件中只保留兼容性指纹，不能从库文件还原完整 Rust Schema。
- 默认工作区是 `~/.yapsb`，显式 `-C DIR` 优先。`config.toml` 记录 `library_id` 与 `[storage]`，`library.sb` 是本地工作库。已同步的工作区另有 `.yapsb-baseline.json`，用于阻止双方修改时的错误覆盖。工作区目录加锁，运行中的 Web 另持数据库文件共享租约。更早的二进制 Blob 库须先用相应旧版完成 [Token 升级](docs/upgrade.md)，再依次做 [0.3 → 0.4 身份迁移](docs/identity.md)、[0.4 → 0.5 内容迁移](docs/content.md)和 [0.5 → 0.6 帖子迁移](docs/post.md)。每步须独立验证，不要让旧程序写新库或原地改旧库。

## 一个库，一个仓库根

`init` 只用于新库，默认 `provider = "local"`、`path = "repo"`，按需创建目录。已有**同模型指纹**的库在新机器上只需安装程序、配置好后端、放好同一库的私有 `config.toml`，执行 `bootstrap` 或 `serve`：本地缺库时自动恢复，已有工作库不自动覆盖。相对路径以工作区为根，支持绝对路径及 `~/`。保留原库身份，不得自行换号。以下为合成示例：

```toml
library_id = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"

[storage]
provider = "rclone"
remote = "demo-stage:archive"
rclone_config = "../private/demo.conf"
```

替换整个 `[storage]` 段，不混用两种配置。配置应保存在受保护目录，权限 0600。命名目标、加密与密钥由外部 rclone 管理。原件 `ab/<hash>.ext` 与固定数据库快照 `library.sb.zst` 同根。原件通过 `put` 显式交付，导入包不会自动上传；`cat` 接收完整 Token。`verify --storage` 核对所有引用键存在性，`verify --originals` 实际读取原件并核验摘要，远端会产生流量。`push` 只上传已验证的数据库快照，`pull` 只恢复工作库，均不复制原件、凭据或 Web 保存查询。详见[同步协议](docs/sync.md)。

## 本地演练（只用随附合成数据）

使用 Linux、稳定 Rust 和 C 工具链。依赖与 Git 提交在 Cargo 清单及锁文件中固定。下例从项目根开始：

```sh
set -eu
umask 077
cargo build --release --locked
bin="$PWD/target/release/yapsb"
lab=$(mktemp -d)
W="$lab/library"
"$bin" -C "$W" init
printf abc | "$bin" -C "$W" put - --ext txt
"$bin" -C "$W" import examples/library.json --dry-run
"$bin" -C "$W" import examples/library.json
"$bin" -C "$W" import examples/library.json
"$bin" -C "$W" import examples/increment.yaml --format yaml --dry-run
"$bin" -C "$W" import examples/increment.yaml --format yaml
"$bin" -C "$W" import examples/increment.yaml --format yaml
"$bin" -C "$W" verify --originals
"$bin" -C "$W" source demo/stage/files props
reply=$("$bin" -C "$W" source demo/stage/comments 1)
"$bin" -C "$W" thread "$reply"
printf '%s' '{"class":"File","groups":["Base.sources[].name"]}' | "$bin" -C "$W" query -
"$bin" -C "$W" serve --port 0
```

按 `created/existing` 核对回执：首包预演与提交均为 `12/0`，重放 `0/12`；增量预演与提交均为 `2/2`，重放 `0/4`。用回复 ID 查询线程，结果中的 `root` 应与 `source demo/stage/posts 1` 查到的主帖 ID 相同。`--port` 只用于合成数据，输出环回地址，不提供登录或静态站点。终端 Ctrl+C 停止。

`local -` 从标准输入接收 `{type,data}`；`replace ID -` 仅替换同类型的无来源记录。`get ID` 是标准实体；`export-jsonl` 则专为旧版对照恢复外层来源。`verify` 不带 `--originals` 时不读取原件，只检查结构和业务规则。新增引用必须交付原件；历史键清单不能证明原件存在。

## 运行边界

业务资料保持只读。可选 `serve --saved-queries DIR` 只启用 Stuffbase 标准保存模块，不在业务工作区建表。目录必须是工作区外、绝对路径、独立的 0700 私有目录。保存项按工作区身份隔离；同一授权范围的所有使用者共享查询，可互相查看、更名和移除，敏感程度等同筛选文本。目录需要单独备份，不随业务快照同步。省略该选项时没有保存能力。

启用时同源网关仍需认证、核对 Origin、拒绝跨站请求；除内容类型外还须向标准 API 透传 `X-Stuffbase-Action` 和 `Sec-Fetch-Site` 的原始值，不合成这些头、不转发凭据。每次升级用锁定 Web 提交核对所有静态模块与样式白名单。

生产使用受限运行目录里的 `serve --socket PATH`。此服务只挂载 Stuffbase 的标准 API，**不提供任何登录功能**。仅允许受信任的同源身份网关访问私有 socket。网关提供同一登录边界下的原版 [Stuffbase Web](https://github.com/stuffbase/stuffbase-web) 模块，只取[锁定提交](stuffbase-web.rev)，可按[组装说明](web/README.md)加入独立的展示组件。不要把工作区放进静态目录。禁用访问日志、缓存和上游重试，校验 Host/Origin，限制请求体及进程内存，不向后端转发凭据。任何能进入浏览器的用户都能读取全库的结构化内容，包括来源、摘要与原始文本。

只有在全部站点用户另获原件读取授权后，才可部署[独立的预览进程](web/README.md#独立原件网关)。该授权包括来源原件，可能比当前内容包含更多信息。不要给 `serve` 增加网络权限或仓库凭据，不得开放静态仓库、通用文件下载、CLI 代理或维护接口。

升级时要停止旧写入，在私有隔离目录复核新快照与旧证据。独立切换后端启动程序、只读工作区与静态资源；保留原服务和旧工作区的回退点，不允许新旧写入并行。确认正式迁移、站点切换、任何远端操作须各有授权。

## 验证与操作指南

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
python3 -B tools/test_upgrade_post.py
python3 -B tools/test_upgrade_content.py
# 已安装 rclone 时，额外运行仅读临时 local 配置的用例
cargo test --locked -- --include-ignored
# 需 Node 22+、Playwright Core、Chromium，且本机有指定 Web 提交
STUFFBASE_WEB=../stuffbase-web BROWSER_EXE=/path/to/chromium node tests/explorer.mjs
```

[严格导入](docs/import.md) · [原件管理](docs/blobs.md) · [元数据快照](docs/sync.md) · [帖子与回复迁移](docs/post.md) · [旧版内容与通信迁移](docs/content.md) · [旧版身份与会话迁移](docs/identity.md) · [旧版 Token 升级](docs/upgrade.md) · [YapKB 历史交接](docs/migration.md)
