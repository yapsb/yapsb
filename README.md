# YapSB · Yet Another Personal Stuffbase

YapSB 是用 Rust 编写的个人档案库。它把文件、文章、邮件和聊天记录组织成可查询的对象，保留每条记录的来源。结构化数据交给 [Stuffbase](https://github.com/stuffbase/stuffbase) 管理，原件存放在本地或 rclone 仓库。浏览界面直接使用 [Stuffbase Web](https://github.com/stuffbase/stuffbase-web)。

**代码公开，资料私有。** 示例使用虚构的「纸月剧场」数据。请把实际工作区、数据库、原件、迁移清单和连接配置放在源码目录之外。服务不内置登录，请勿直接暴露到公网。

![合成示例：从文件查看来源和反向引用](docs/demo.png)

## 唯一的模型声明

- [domain.rs](src/domain.rs) 声明 `Base.sources: Set<Source>`，以 `unique("Base.sources[].name", "Base.sources[].id")` 在所有子类之间约束同一来源键。`Source` 是内联值，不分配额外实体 ID。`Base` 是这个应用的真实父类，不是 Stuffbase 强加的虚拟根。
- `BlobId` 是 `Token`，值为小写 `SHA256.ext`，相对键为 `前两位/SHA256.ext`。`File`、`FileEntry`、`Source.original` 与 Markdown 中的 `blob:` 引用使用同一格式。不建原件实体、不猜扩展名、不查映射。`Markdown` 仍是 `Text`。
- [领域校验](src/validation.rs) 和 [Markdown 解析](src/markdown.rs) 用于导入、编辑或显式维护。普通服务只需 `SB::open_readonly(path, &MODEL)` 和 `sb.read_api().respond(req)`，不经过业务解码或检查。标准 API 的字段、查询能力、对象和样本都来自同一份模型。文件中只保留兼容性指纹，不能从库文件还原完整 Rust Schema。
- 默认工作区是 `~/.yapsb`，显式 `-C DIR` 优先。`config.toml` 记录 `library_id` 与 `[storage]`，`library.sb` 是本地工作库。已同步的工作区另有 `.yapsb-baseline.json`，用于阻止双方修改时的错误覆盖。工作区目录加锁，运行中的 Web 另持数据库文件共享租约。旧版二进制 Blob 与新版 Token 指纹不相容，必须[离线升级](docs/upgrade.md)。不要让旧程序写新库或原地改旧库。

## 一个库，一个仓库根

`init` 只用于新库，默认 `provider = "local"`、`path = "repo"`，按需创建目录。已有库在新机器上只需安装程序、配置好后端、放好同一库的私有 `config.toml`，执行 `bootstrap` 或 `serve`：本地缺库时自动恢复，已有工作库不自动覆盖。相对路径以工作区为根，支持绝对路径及 `~/`。保留原库身份，不得自行换号。以下为合成示例：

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
"$bin" -C "$W" import examples/increment.yaml --format yaml
"$bin" -C "$W" verify --originals
"$bin" -C "$W" source demo/stage/files props
printf '%s' '{"class":"File","groups":["Base.sources[].name"]}' | "$bin" -C "$W" query -
"$bin" -C "$W" serve --port 0
```

`--port` 只用于合成数据，输出环回地址，不提供登录或静态站点。终端 Ctrl+C 停止。`local -` 从标准输入接收 `{type,data}`；`replace ID -` 仅替换同类型的无来源记录。`get ID` 是标准实体；`export-jsonl` 则专为旧版对照恢复外层来源。`verify` 不带 `--originals` 时不读取原件，只检查结构和业务规则。新增引用必须交付原件；历史键清单不能证明原件存在。

## 运行边界

业务资料保持只读。可选 `serve --saved-queries DIR` 只启用 Stuffbase 标准保存模块，不在业务工作区建表。目录必须是工作区外、绝对路径、独立的 0700 私有目录。保存项按工作区身份隔离；同一授权范围的所有使用者共享查询，可互相查看、更名和移除，敏感程度等同筛选文本。目录需要单独备份，不随业务快照同步。省略该选项时没有保存能力。

启用时同源网关仍需认证、核对 Origin、拒绝跨站请求；除内容类型外还须向标准 API 透传 `X-Stuffbase-Action` 和 `Sec-Fetch-Site` 的原始值，不合成这些头、不转发凭据。每次升级用锁定 Web 提交核对所有静态模块与样式白名单。

生产使用受限运行目录里的 `serve --socket PATH`。宿主只挂载 Stuffbase 的只读 API，**不提供任何登录功能**。仅允许受信任的同源身份网关访问私有 socket。网关提供同一登录边界下的原版 [Stuffbase Web](https://github.com/stuffbase/stuffbase-web) `public/`，只取 [锁定提交](stuffbase-web.rev)，不开放目录或个人应用资源。不要把工作区放进静态目录。禁用访问日志、缓存和上游重试，校验 Host/Origin，限制请求体及进程内存，不向后端转发凭据。不要另外启用文件、预览、聊天或维护接口。任何能进入浏览器的用户都能读取全库的结构化内容，包括来源、摘要与原始文本。

升级时要停止旧写入，在私有隔离目录复核新快照与旧证据。独立切换后端启动程序、只读工作区与静态资源；保留原服务和旧工作区的回退点，不允许新旧写入并行。确认正式迁移、站点切换、任何远端操作须各有授权。

## 验证与操作指南

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
# 已安装 rclone 时，额外运行仅读临时 local 配置的用例
cargo test --locked -- --include-ignored
# 需 Node 22+、Playwright Core、Chromium，且本机有指定 Web 提交
STUFFBASE_WEB=../stuffbase-web BROWSER_EXE=/path/to/chromium node tests/explorer.mjs
```

[严格导入](docs/import.md) · [原件管理](docs/blobs.md) · [元数据快照](docs/sync.md) · [Token 升级](docs/upgrade.md) · [历史交接](docs/migration.md)
