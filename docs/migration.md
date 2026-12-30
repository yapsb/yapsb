# 历史步骤：从 YapKB 3.4.0 离线迁移到 YapSB 0.1.x

> **仅配合 0.1.x 旧程序使用。** 这里的 `tools/migrate.py` 和 `--legacy-manifest` 针对旧二进制 Blob 工作区，不能把 0.4 CLI 传给 `--yapsb`。若目标为 0.4，先在隔离目录按本页交接，再用旧程序完成 [Token 升级](upgrade.md)，最后从核实过的 0.3 库做[身份与会话迁移](identity.md)（`yapsb help guide identity`）。每一阶段须独立验证。旧清单只有迁移意义，不是现役存储索引。

这是一次性、单向的元数据交接，不是同步或发布。只在私有离线实验目录运行，**不要把正式工作区、远端、连接配置或凭据交给脚本**。工具不执行 SQL，不复制或改写旧库，不另建中转数据库，不读原件，不运行旧版 `push`、`pull`、`status --check` 或 `verify --storage`。还原只在全新目录用 YapSB 0.1.x 建目标库。不修改、清理或替换旧工作区。

## 先用合成数据演练

需要 Python 3.9+ 标准库、已核实版本的两个本地可执行文件：`OLD` 指 YapKB 3.4.0，`YAPSB_01` 指 YapSB 0.1.x。在项目根运行，路径由调用者指定：

```sh
umask 077
python3 -B tools/test_migrate.py --yapkb "$OLD"
# 备好旧版 YapSB 0.1.x 后再跑本阶段全链路：
python3 -B tools/test_migrate.py --yapkb "$OLD" --yapsb "$YAPSB_01"
```

演练在独立临时目录生成纸月剧场测试库，覆盖 501 条消息、跨页负游标、i64 两端、正文空白、来源证据、别名和无来源本地记录。使用固定的**测试**库标识模拟外部回执，不能据此认定已提取旧库身份。负例的拒绝诊断正常，最终退出码应为 0。

## 输入先决条件

- 使用已经独立提供、冻结、核实完整的**未压缩**旧库单文件快照。只接受单独目录，里面只有这个普通文件和预先备好的零字节 `.yapkb.lock`。旧 CLI 会以可写方式打开该锁；预置空锁可避免它创建文件。不要从活跃数据库取单个文件，不要移除 WAL、日志、配置或其他文件来绕过检查。快照和锁都不能是符号链接或硬链接。整个实验窗口禁止其他写入者。
- `LIBRARY_ID` 必须来自与该快照对应、已独立核实的离线回执，原样保留 32 位小写十六进制值。旧版独立文件 `verify` 校验内部身份格式，**不会输出身份**。脚本无法证明外部 ID 与旧库确实对应；不能核实就停止，不得猜测、生成或借用其他库的 ID。
- `SNAPSHOT_SHA256` 为该未压缩文件已独立确认的 SHA-256（64 位小写十六进制），不是旧回执中压缩包的 `snapshot_sha256`。输入摘要和身份的对应关系必须另行保全。脚本在导出前后重算文件摘要，不以此替代来源核实。
- `BUNDLE` 和 `TARGET` 是隔离源目录之外、相互独立的两个**尚不存在**的私有路径，父目录已存在。不要先 `init`。只使用可信本地程序和目录。CLI 子进程不继承登录环境，运行时不需要存储后端。临时 ID 列表、导出物、回执和目标库均是敏感数据；不要放入项目、共享日志或版本控制。

## 分步执行

```sh
set -eu
umask 077
python3 -B tools/migrate.py export "$SNAPSHOT" "$BUNDLE" \
  --yapkb "$OLD" --library-id "$LIBRARY_ID" --sha256 "$SNAPSHOT_SHA256"
# 独立审阅并保全回执和导出物，核实目标后才还原。
python3 -B tools/migrate.py restore "$BUNDLE" "$TARGET" --yapsb "$YAPSB_01"
# 可在保持停写的同一目标独立重跑对照，不再执行还原。
python3 -B tools/migrate.py compare "$BUNDLE" "$TARGET" --yapsb "$YAPSB_01"
```

1. `export` 用旧 CLI 的 `verify`、`list`、`get --db … -` 顺序读出全部记录，并逐行核对 ID。保留每个 `{id,type,sources,data}` 的值，包括空值、正文、来源路径、原稿摘要、引用及其顺序，不重编号或重放导入包。仅替换 `Chat.messages` 的 `deferred` 标记：按会话逐页读取 `messages`，把位置原样配对为 `{"positioned":[{"position":"-3","value":"42"}]}`；位置和链接都是十进制字符串，不按时间重新排序。输出 `entities.jsonl`。旧 CLI 的 `blobs --db …` 输出逐字节保存为 `legacy-keys.jsonl`，每行含 `sha256,size,path,aliases`，完整保留 `blobs/` 前缀。最后写入 `receipt.json`，包括身份、未压缩快照摘要、两个文件的摘要及分类计数。
2. `restore` 复核导出文件摘要，建立空目录，调用 `"$YAPSB_01" -C DIR restore-jsonl - --library-id ID --legacy-manifest PATH`，从标准输入交付实体流，然后自动执行 `compare`。不把旧目录或基线用作新工作区。仅保留过渡键清单，不把物理键混入实体，也不尝试移动或重命名原件。
3. `compare` 复核导出物及目标清单摘要，读取 YapSB 0.1.x `status` 的 `library_id`，再用 `export-jsonl` 按 ID 升序逐行比较。JSON 对象键顺序和排版不计；仅对 `Chat.messages` 的稠密数组还原从 0 开始的显式位置。其余值、字符串内容、类型、数组顺序、行数和 ID 都必须相同。差异报告行号，不输出正文。

以每一步的退出码为准。失败保留现场，不把残缺导出当作回执，不自动重试、覆盖或清理。摘要只能发现相对已知回执的变化；回执不是签名，应在导出后独立保管核对。通过仅说明离线 CLI 可见的实体、指定身份及登记清单一致，**不证明原件存在、内容摘要正确、远端状态一致或可以切换**。派生缓存、同步基线和后端配置不在迁移范围。保留旧快照、证据和回退点；正式切换、原件核验或写入均需另行授权。
