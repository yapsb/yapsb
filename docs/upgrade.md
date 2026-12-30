# 历史步骤：用旧版 YapSB 离线升级原件引用到 Token

> **不是 0.4 的恢复步骤。** 这里的转换只改原件键，不改旧身份和会话结构。须用与旧二进制 Blob 库匹配的旧版导出，并用仍含 `Chat` 的旧版 Token CLI（下文 `YAPSB_03` 指已核实的 0.3 程序）恢复、验证、回导和对照。已有 0.3 库请直接阅读[身份与会话迁移](identity.md)（`yapsb help guide identity`）。不要用 0.4 直接恢复本页的转换结果。

仅适用于**旧 YapSB 的 `export-jsonl`**，不是更早的 YapKB 导出、导入包或可在线运行的迁移命令。`upgrade_tokens.py` 只处理文件，不打开数据库、原件、后端或配置，也不建立工作区。先冻结并独立核实同一批次的导出与旧键清单，在项目外的私有隔离目录保全输入、摘要、旧程序和回退点；不要以正在使用的工作区为输入或输出。所有文件按敏感资料管理。

使用 Python 3.9+ 和已在离线环境核实的 `markdown-it-py`（合成测试使用 3.0.0）。从项目根执行：

```sh
set -eu
set -C
umask 077
python3 -B tools/test_upgrade_tokens.py
python3 -B tools/upgrade_tokens.py convert "$OLD" "$MANIFEST" "$NEW"
# 停在这里复核。单独授权后在全新隔离工作区 restore-jsonl，验证并重新 export-jsonl。
# INVENTORY 是经独立核对的每行一个 hash.ext 的原件键列表，非旧清单 JSONL。
mkdir -m700 "$STAGE"
"$YAPSB_03" -C "$STAGE" restore-jsonl "$NEW" --library-id "$ID" --inventory "$INVENTORY"
"$YAPSB_03" -C "$STAGE" verify
"$YAPSB_03" -C "$STAGE" export-jsonl > "$REEXPORTED"
# REEXPORTED 必须来自新的只读导出；不能用 NEW 自证恢复成功。
python3 -B tools/upgrade_tokens.py compare "$OLD" "$MANIFEST" "$REEXPORTED"
```

恢复只产生默认配置和 SB 文件。保留库 ID，按相应旧版配置说明选择已授权后端，再验证。清单与工作区分离。若启用 Web 保存查询，应在冻结写入时通过标准 API 导出并在隔离的新指纹存储中按逆序重存，逐项比对名称、顺序、字段、布局和回放结果。不得改写旧指纹或复用旧保存库直接写入。

`NEW` 必须不存在，父目录可信且支持硬链接。脚本先写入同目录私有临时文件，完成时才以不覆盖方式发布。检查退出码；失败立即停止，保留现场，不凭输出文件存在认定成功。成功仅输出汇总数字；错误不回显路径、正文或键。

- 两种模式都逐条校验全部清单，包括没有被引用的条目。每行精确为 `sha256,size,path,aliases`；`sha256` 是 64 位小写十六进制，大小为非负有符号 64 位整数。主路径必须为 `blobs/前两位/摘要.扩展名`，扩展名匹配 `[a-z0-9_-]{1,190}`。别名列表须为同一摘要的合法路径，允许旧式无扩展名别名。拒绝重复摘要、重复路径、重复 JSON 键、未知或缺失的清单字段、无主扩展名和找不到主键的引用。绝不根据别名、文件名、内容或类型猜测扩展名。
- 旧行按正整数 ID 递增，外层为 `id,type,sources,data`。仅将 `File.blob`、`FileCollection.entries[].blob`（包括 `positioned` 的 `value`）及非空 `sources[].original` 替换为主路径最后一段 `摘要.扩展名`。不补默认值、不重排列表、不重编号。完整领域约束仍由 Rust 恢复与验证负责。
- 只检查 `Writing.body` 和 `Email`、`Comment`、`ChatMessage` 的 `message.body`。用 CommonMark 加表格扩展解析链接和图片，再用唯一标记重解析以确定字面 `blob:摘要` 的源位置，插入后复查目标序列。可处理行内、带标题、自动链接和共享参考定义，不全局替换，不改代码或普通文本。已有主键后缀的目标保持不变；转义或实体编码导致无法定位、非主键后缀或解析结果不确定时停止。**必须另用 Rust 的 Markdown 解析器逐篇核对旧、新目标和修改范围**；两种解析器可能有差异，不要用正则兜底。
- `compare` 重新读取旧行并从新导出反推：校验结构引用的完整主键后还原摘要，只在旧文计算的精确位置撤销对应后缀，再逐行比较全部 JSON 值。对象键顺序、JSON 转义写法和行排版不计；实体顺序、类型、位置、所有数组、空值和解码后正文的 UTF-8 字节（包括换行）均须一致。
- `manifest`、`aliases` 是主键和别名数；`entities` 是实体数；`files`、`entries`、`sources`、`markdown` 是各处引用次数（共享定义按实际链接计，含已有主键链接）。`referenced` 和 `unreferenced` 按不同摘要计。未引用不等于可删除。

这不能证明清单来源、原件存在、实际大小或内容一致，也不能证明服务可切换。不上传、不删除、不替换旧库；原件核验、恢复、发布、远端操作和切换须分别确认。

本阶段对照通过后，若目标为 0.4，保留这一阶段的全部证据，从核实过的 0.3 工作区按[下一阶段指南](identity.md)重新导出，在另一全新目录迁移。不要复用本页的输出路径或跳过中间验证。
