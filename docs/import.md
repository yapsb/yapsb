# 导入 v3 标准包

导入器接收数据，不执行转换脚本，不读取包内的路径，也不上传原件。先在隔离工作区核对证据、来源键和引用，固定同一份包做预演、提交和重放。预演成功并不意味着已获正式写入授权。

**0.6.0 沿用包版本 `3`，但主帖和回复统一用 `Post`。** 不再接受 `Publication`、`Comment`，也不接受旧 `resource`、`message` 父层或旧附件条目。旧包须按新模型重新生成；已有 0.5 工作库须[离线迁移](post.md)（`yapsb help guide post`），不能靠重放导入包升级。更早的库先用对应版本逐步迁到 0.5。

```sh
yapsb -C DIR import FILE --dry-run
yapsb -C DIR import FILE
yapsb -C DIR import FILE --format yaml --dry-run
```

默认 JSON；第三行用于 YAML 包。回执中的 `created`、`existing` 分别统计新建、复用的实体数，`dry_run` 标明是否预演；`bindings` 按输入顺序列出 `{key,id,outcome}`，`outcome` 为 `Created` 或 `Existing`。`Existing` 可能补入新来源或群体成员。预演与提交在写事务中执行相同的校验和写入，预演最后回滚，不预留 ID。任一项失败，整批不写入。

## 从一条消息开始

以下是虚构的纸月剧场资料，不需要原件。在已初始化的空工作区预演和首次提交均应为新增 4、已有 0（群体、发言人、文字、消息）；原样重放应为新增 0、已有 4。

```json
{
  "version": 3,
  "entities": [
    {"key":"c","type":"Identity","sources":[{"name":"stage","id":"demo/stage/chat"}],
     "data":{"name":"纸月剧场","members":[{"identity":"@p","role":"灯光"}]}},
    {"key":"p","type":"Identity","sources":[{"name":"stage","id":"demo/stage/lights"}],
     "data":{"name":"灯光师甲"}},
    {"key":"text","type":"Writing","sources":[{"name":"stage","id":"demo/stage/chat/42/body"}],
     "data":{"content":{"record":{"creator":"@p"}},"body":"蓝灯就绪。"}},
    {"key":"m","type":"ChatMessage","sources":[{"name":"stage","id":"demo/stage/chat/42"}],
     "data":{"record":{"creator":"@p","tags":["试灯"]},"contents":["@text"],
             "group":"@c","position":"09223372036854775808"}}
  ]
}
```

以下增量向同一会话补录来源位置 `-1` 的系统通知。通过来源键找到原群体；`members: []` 不清除灯光师甲，也不用重述位置 `0` 的消息。接着上例预演和首次提交均应为新增 2、已有 1；原样重放应为新增 0、已有 3。

```yaml
version: 3
entities:
  - key: room
    type: Identity
    sources: [{name: stage, id: demo/stage/chat}]
    data:
      name: 纸月剧场
      members: []
  - key: notice
    type: Writing
    sources: [{name: stage, id: demo/stage/chat/41/body}]
    data: {body: 试灯开始。}
  - key: start
    type: ChatMessage
    sources: [{name: stage, id: demo/stage/chat/41}]
    data:
      record: {tags: [试灯]}
      contents: ['@notice']
      group: '@room'
      position: '09223372036854775807'
      is_system: true
```

## 身份和重放

- 顶层只有 `version: 3`、`entities` 和可选 `blobs`。每项必须有 `key`、具体实体 `type`、非空 `sources` 及对象 `data`。业务字段和父结构以[领域声明](../src/domain.rs)为准。`sources` 仅写在实体外层，导入器负责放入继承的 `Base`。拒绝未知字段、重复键、`deferred` 列表和不规范的值；YAML 中字符串形式的数字、日期、`@key` 请加引号。
- `key` 只在本包内有效，全包唯一。引用可向前或向后写 `"@key"`，也可以用同库导入前已有 ID 的规范正整数**字符串**。不能用数字猜测本批即将分配的 ID。换库须按来源重新绑定。
- 每个来源是 `{name,id,path?,original?}`。`name` 和 `id` 均非空且不含首尾空白；两者组成的稳定键在全包、全库分别唯一。`path` 是证据中的路径文字，`original` 是含扩展名的完整原件键。重述旧键时两者都必须一致，省略等于 `null`，不是忽略比较。
- 所有键都未命中则新建；恰好命中一个实体则校验类型、绑定引用后的规范化业务内容和重述证据，补充新键并保留全部未重述来源。一项命中多个实体或多项命中同一实体均拒绝。仅提交新键不会根据同名、同账号或同摘要自动合并。
- 有序列表可用数组（从位置 0 开始）或 `positioned`（位置为唯一的有符号 64 位规范十进制字符串）；集合按值去重，不保序。聊天消息的位置不是列表位置字段，编码见下文。

### 内容和传递

- `Content` 是抽象父类，不是可导入的实体。`Writing`、`File`、`FileCollection` 的标题放 `data.content.title`，记录信息放 `data.content.record`。`Writing.body` 是非空白 Markdown，`File.blob` 是完整原件键，`FileCollection.entries` 是非空的有序列表，每项含非空白 `title` 和 `blob`。不为分类建立文件集合或索引 `Writing`。
- `Post`、`Email`、`ChatMessage` 的记录信息直接放 `data.record`。`Record.tags` 默认空集。按相同标签跨类型查时间线，不沿引用自动打标签。上例只标注了两条消息，查询“试灯”不会把两篇正文也算进去。标签变更不是合法的重放增量，见 `yapsb help guide tags`。
- `Post.body` 和 `Email.body` 均为可选的 `Writing` **链接**。`attachments` 直接引用任意具体内容，如 `["@photo","@draft"]`，默认空。帖子的附件是可重复的有序列表，主帖和回复都至少要有正文或一个附件；邮件的附件是去重、不保序的集合，可以只存邮件头。邮件主题仍在 `data.title`，不是正文的标题。
- `ChatMessage.contents` 是非空有序列表，直接引用任意具体内容，允许交错、重复；没有单独的 `body`。附件和内容链接都不能写成带标题的对象；需保留原名和原顺序时，核对并保全原始证据。
- 正文与通信各用独立来源键，例如上文的 `demo/stage/chat/42/body` 和 `demo/stage/chat/42`。只在有依据时才复用同一稿本，不能仅凭文字相同合并不同发言。原话与实际署名分开核实；不添加 AI 生成的正文、摘要或导航。

### 主帖与回复

`Post.reply_to` 省略或为 `null` 表示主帖，否则必须指向直接父帖，不能自指或间接成环。不要写 `publication`、`contents` 或 `root`。例如，主帖的 `data` 可写 `{"body":"@draft"}`，回复它的帖子可写 `{"reply_to":"@post","attachments":["@photo"]}`；若再回复这张照片，就引用这条回复的包内键，不能仍填 `"@post"`。这里 `post` 是主帖的键，`draft` 和 `photo` 分别是稿件和照片的键。

新增回复用独立来源键，不修改父帖。同来源重放时必须保留原直接父帖、正文、附件位置和互动数据等业务内容，不能用重放改挂父帖或刷新点赞数；漏填 `reply_to` 不是“保持原值”。提交后用 `yapsb -C DIR thread ID` 从任一帖核对完整线程，普通 `reply_to` 反链只列直接回复。

### 群体、成员和消息

- `Identity.members` 省略或为 `null` 表示原子身份，须有 `name` 或账号；`[]` 或非空集合表示群体身份，可以两者都没有。账号的 `namespace`、`value` 始终成对提供。
- 每个 `Member` 必须用 `identity` 引用身份，可带 `role`。同一身份不同角色可并存。允许群体包含子群体，禁止自环或经其他群体成环。
- **业务字段只有群体成员可增量合并。** 同来源重放时，新旧双方都显式提供非 `null` 的 `members` 才取并集；`[]` 不删除成员，省略或写 `null` 不能用于重放群体。反向也不能把原子身份改成群体。名称、账号等其他业务字段仍须一致。
- 每条 `ChatMessage` 都须提供 `group`（指向群体身份）和组内唯一的 `position`。新消息用独立来源键和未占用的位置；不能覆盖旧位置或移动已有消息。已知的 `record.creator` 必须是该群体的直接成员，只在子群中出现不算。`reply_to` 不能跨组。整库合并结果须通过[领域校验](../src/validation.rs)。
- `position` 是 20 位 ASCII 十进制**字符串**。将来源的 `i64` 位置加 `2^63`，左补零至 20 位，范围为 `00000000000000000000` 至 `18446744073709551615`。例如 Python 中对已核实范围的整数 `p` 用 `f"{p + (1 << 63):020d}"`；`-1` 得 `"09223372036854775807"`，`0` 得 `"09223372036854775808"`。用整数计算，不经浮点数；按组筛选后按字符串升序即可还原顺序。

## Markdown 与原件

`Writing.body` 按 Markdown 解析。**允许正文内链，不建议用内链组织分类。** 保留有语境的引用；主题用 `Record.tags`，附件和回复用对应结构化字段。行内代码、围栏代码块和普通文字不参与链接绑定。

- `[之前的文章](entity:@draft)` 绑定为 `entity:库内ID`，指向实体本身。`![海报](file:@poster)` 指向 `File` 的字节；`[扫描页](file:@pages#-5)` 指向 `FileCollection` 的位置 `-5`，不是排序后的下标。两种 `file:` 地址在导入时改写成完整 `blob:` 键，不是持久的实体链接。使用字面行内地址，`@` 后仅用英文字母、数字及 `_.-:/`，也可直接使用同库已有 ID；缺失目标、类型或位置错误会拒绝。内嵌图片不能指向 `entity:`。
- 保留原文的外部网址，如 `[原公告](https://stage.example.invalid/news)`；外部链接不触发下载。原件链接和内嵌图片也可直接使用 `blob:` 加完整键，例如 `[道具表](blob:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad.txt)`。不接受相对路径、远程图片、原始 HTML 或未解析的引用式链接。历史正文如有冲突，须先审定处理办法，不自动剥除链接。

`Source.original`、`File.blob`、`FileEntry.blob` 和正文 `blob:` 后的键均为一个完整文件名：64 位小写十六进制 SHA-256、一个英文句点、1 至 190 个 `[a-z0-9_-]` 字符，总长不超过 255 字节。拒绝裸摘要、多重扩展名、目录和大写字母。不会根据来源路径、标题或内容猜扩展名。其他 `Token`（如标签）即使与文件名相同，也不是原件引用。

预演和提交都会对新实体引用的原件（含正文、文件和来源）以及旧实体新增来源的 `original` 按**完整键**去重后调用原件检查；未交付即失败。同一摘要下的 `.jpg` 和 `.png` 分别交付、核验，不可相互替代。纯重放不会重新检查历史原件，不代替[原件核验](blobs.md)。

可选的 `blobs` 数组仅是声明，不建立目录、下载文件或证明交付。每项为 `{sha256,size,path,aliases?}`，`sha256` 仍是 **不带扩展名** 的小写摘要，`size` 为非负且不超过 `i64::MAX` 的整数。`path` 和每个 `aliases` 项均须为 `blobs/xx/摘要.扩展名`，`xx` 是摘要前两位，摘要必须与 `sha256` 一致。每个完整键都须被本包引用；同一摘要的多个键合在一项里，不可重复路径或重复声明摘要。别名不用于回退查找。不会持久化或跨包比较声明的长度和路径；实际原件由独立后端核验。参见[合成示例](../examples/library.json)。
