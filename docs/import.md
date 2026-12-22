# 导入 v3 标准包

导入器接收数据，不执行转换脚本，不读取包内的路径，也不上传原件。先在隔离工作区核对证据、来源键和引用，固定同一份包做预演、提交和重放。预演成功并不意味着已获正式写入授权。

```sh
yapsb -C DIR import FILE --dry-run
yapsb -C DIR import FILE
yapsb -C DIR import FILE --format yaml --dry-run
```

默认 JSON；第三行用于 YAML 包。回执中的 `created`、`existing` 分别统计新建、复用的实体数，`dry_run` 标明是否预演；`bindings` 按输入顺序列出 `{key,id,outcome}`，`outcome` 为 `Created` 或 `Existing`。`Existing` 可能补入新来源、参与者和消息位置。预演与提交在写事务中执行相同的校验和写入，预演最后回滚，不预留 ID。任一项失败，整批不写入。

## 从一条消息开始

以下是虚构的纸月剧场资料，不需要原件。在已初始化的空工作区预演应看到新增 3；提交后原样重放应为新增 0、已有 3。

```json
{
  "version": 3,
  "entities": [
    {"key":"c","type":"Chat","sources":[{"name":"stage","id":"demo/stage/chat"}],
     "data":{"name":"纸月剧场","participants":["@p"],"messages":{"positioned":[{"position":"20","value":"@m"}]}}},
    {"key":"p","type":"Identity","sources":[{"name":"stage","id":"demo/stage/lights"}],
     "data":{"name":"灯光组"}},
    {"key":"m","type":"ChatMessage","sources":[{"name":"stage","id":"demo/stage/chat/42"}],
     "data":{"message":{"record":{"creator":"@p"},"body":"蓝灯就绪。"}}}
  ]
}
```

以下增量向同一会话补录较早的一条消息。虽然没有重述灯光组，原成员和位置 `20` 仍保留。首次提交新增 1、已有 1。

```yaml
version: 3
entities:
  - key: room
    type: Chat
    sources: [{name: stage, id: demo/stage/chat}]
    data:
      name: 纸月剧场
      messages:
        positioned: [{position: '-5', value: '@start'}]
  - key: start
    type: ChatMessage
    sources: [{name: stage, id: demo/stage/chat/41}]
    data:
      message: {body: 试灯开始。}
      is_system: true
```

## 身份和重放

- 顶层只有 `version: 3`、`entities` 和可选 `blobs`。每项必须有 `key`、具体实体 `type`、非空 `sources` 及对象 `data`。业务字段和父结构以[领域声明](../src/domain.rs)为准。`sources` 仅写在实体外层，导入器负责放入继承的 `Base`。拒绝未知字段、重复键、`deferred` 列表和不规范的值；YAML 中字符串形式的数字、日期、`@key` 请加引号。
- `key` 只在本包内有效，全包唯一。引用可向前或向后写 `"@key"`，也可以用同库导入前已有 ID 的规范正整数**字符串**。不能用数字猜测本批即将分配的 ID。换库须按来源重新绑定。
- 每个来源是 `{name,id,path?,original?}`。`name` 和 `id` 均非空且不含首尾空白；两者组成的稳定键在全包、全库分别唯一。`path` 是证据中的路径文字，`original` 是含扩展名的完整原件键。重述旧键时两者都必须一致，省略等于 `null`，不是忽略比较。
- 所有键都未命中则新建；恰好命中一个实体则校验类型、绑定引用后的规范化业务内容和重述证据，只补充新键并保留全部未重述来源。一项命中多个实体或多项命中同一实体均拒绝。仅提交新键不会根据同名、同账号或同摘要自动合并。
- 有序列表可用数组（从位置 0 开始）或 `positioned`（位置为唯一的有符号 64 位规范十进制字符串）；集合按值去重，不保序。只有 `Chat.messages` 和 `Chat.participants` 允许增量，省略或为空不删除历史。已有位置只能重述同一消息，消息必须恰有一个会话位置；已知作者必须显式列为成员，回复不能跨会话。会话名等其他字段仍须相同。整库合并结果须通过[领域校验](../src/validation.rs)。

## Markdown 与原件

正文按 Markdown 解析，不替换代码片段或普通文字。`[记录](entity:@m)` 绑定为 `entity:库内ID`；`![图](file:@f)` 指向 `File`；`[图](file:@set#-5)` 指向 `FileCollection` 的位置 `-5`，不是排序后的下标。两种文件地址均改写为 `blob:摘要.扩展名`，也可直接写这种地址。`entity:` 和 `file:` 必须使用字面行内地址，`@` 后仅用英文字母、数字及 `_.-:/`，也可直接使用既有 ID。缺失目标、类型或位置错误、原始 HTML 和未解析引用均会拒绝。

`Source.original`、`File.blob`、`FileEntry.blob` 和正文 `blob:` 后的键均为一个完整文件名：64 位小写十六进制 SHA-256、一个英文句点、1 至 190 个 `[a-z0-9_-]` 字符，总长不超过 255 字节。拒绝裸摘要、多重扩展名、目录和大写字母。不会根据来源路径、标题或内容猜扩展名。其他 `Token`（如标签）即使与文件名相同，也不是原件引用。

预演和提交都会对新实体引用的原件（含正文、文件和来源）以及旧实体新增来源的 `original` 按**完整键**去重后调用原件检查；未交付即失败。同一摘要下的 `.jpg` 和 `.png` 分别交付、核验，不可相互替代。纯重放不会重新检查历史原件，不代替[原件核验](blobs.md)。

可选的 `blobs` 数组仅是声明，不建立目录、下载文件或证明交付。每项为 `{sha256,size,path,aliases?}`，`sha256` 仍是 **不带扩展名** 的小写摘要，`size` 为非负且不超过 `i64::MAX` 的整数。`path` 和每个 `aliases` 项均须为 `blobs/xx/摘要.扩展名`，`xx` 是摘要前两位，摘要必须与 `sha256` 一致。每个完整键都须被本包引用；同一摘要的多个键合在一项里，不可重复路径或重复声明摘要。别名不用于回退查找。不会持久化或跨包比较声明的长度和路径；实际原件由独立后端核验。参见[合成示例](../examples/library.json)。
