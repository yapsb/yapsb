# YapSB 领域模型与字段参考

只有具体实体 `Entity` 可独立建档。抽象父类 `Abstract` 提供继承字段，内联值 `Value` 随拥有者保存，没有独立 ID。各节只列直接声明的字段；“建议”是整理方法，不是写入校验。另见 `yapsb help practices`。

v3 导入时，非空 `sources` 与 `type`、`data` 同级，由导入器放入 `Base`。业务字段写在 `data`，沿 `Parent<T>` 嵌套，如稿件的 `data.content.record.creator` 和邮件的 `data.record.creator`。父层可省略取默认值，不能填 `null`。`Link<T>` 指向 `T` 或其子类的实体，导入可写包内引用 `"@crew"` 或同库已有 ID 字符串 `"42"`。

`Option<T>` 可省略或写 `null`，仍须满足组合约束。`Token` 非空且无首尾空白；`Text` 可为空串。`Set<T>` 去重、不保序；`List<T>` 按位置排序。`BlobId` 是完整原件键 `hash.ext`，`Markdown` 是不含原始 HTML 的正文，入库后分别为 `Token` 和 `Text`。

`DateTime` 用字符串保留已知精度，例如 `"2024"`、`"2024-05"`、`"--02-29"` 或 `"2024-05-16T09:30+08:00"`。`UInt` 为 0 到 `i64::MAX` 的整数，`bool` 为 `true` 或 `false`。未知不等于零或否。列表位置、原件键格式及正文链接规则见 `yapsb help guide import`。

## Base

`Abstract`，所有实体的共同根，没有父类。用它追溯一条记录由哪些来源支持，而不是单独为来源建档。

- `sources` `Set<Source>`：本实体的来源证据，默认空集；本地无来源记录可为空，v3 导入必须在实体外层提供非空 `sources`，不能放进 `data`。同一来源键不能重复，重放时省略旧来源不会删除它。

## Source

`Value`，无父类，内联于 `Base.sources`。一项对应一条外部记录；`(name, id)` 是跨实体类型的全库唯一键。重述旧键时 `path` 和 `original` 必须分别与旧值一致，省略按 `null` 比较。

- `name` `Token`：必填的来源范围，如 `demo/stage/mail`。建议使用稳定的来源名称，不用可能变化的发件人昵称。
- `id` `Token`：必填的来源内标识，如 `101`；与 `name` 配对定位原记录。建议沿用原系统的稳定编号，不用包内临时 `key` 或本库实体 ID 代替。
- `path` `Option<Text>`：证据中记载的原路径，如 `道具/清单.txt`；未知可省略。导入器不会到该路径读取文件。
- `original` `Option<BlobId>`：承载这条来源证据的原件键，如导出的邮件原文对应的键；无原件可省略，不能只给摘要或目录路径。

## FileEntry

`Value`，无父类，内联于 `FileCollection.entries`。适合按顺序保存一组分镜中的一张图；建议在成员需要独立来源或独立被链接时改用 `File`。

- `title` `Text`：必填的成员标题，如“第一幕分镜”；去掉首尾空白后不能是空串，集合总标题不能代替它。
- `blob` `BlobId`：必填，指向该成员的实际文件内容；使用完整原件键，不能填 `File` 的实体 ID。

## Member

`Value`，无父类，内联于 `Identity.members`。表示一个身份在这个群体中的一项成员关系，不是独立的联系人档案。

- `identity` `Link<Identity>`：必填，直接成员的身份。可指向原子身份或另一个群体；禁止指向群体自身，也不能经其他群体绕回自身。
- `role` `Option<Token>`：该成员在这个群体中的角色，如“编剧”；未知可省略。同一身份的不同角色可并存，身份和角色均相同的条目只保留一份。

## Identity

`Entity`，继承 `Base`。记录材料中的原子身份或群体身份，均可作作者、参与者或收件人。区分两者看 `members`，不看名字。同一账号可以有不同历史署名；同名也不证明是同一个人。

- `base` `Parent<Base>`：承载该身份本身的来源；可省略取默认值，不是关联联系人的位置。
- `namespace` `Option<Token>`：账号所属体系，如 `email`；必须与 `value` 同时提供或同时省略，不是来源键的 `name`。
- `value` `Option<Token>`：体系内的账号值，如 `props@example.invalid`；仅知署名时与 `namespace` 一起留空，不能单独提供。
- `name` `Option<Token>`：材料中的署名或群体名称，如“道具组”；没有完整账号的原子身份必填，群体可匿名。建议保留当时写法，不以今天的联系人名称覆盖。
- `relation` `Option<Token>`：与这次身份记录相伴的关系称谓，如“同组”；未知可省略。建议按来源记录，不据此认定联系人归属。
- `members` `Option<Set<Member>>`：省略或 `null` 表示原子身份，须有账号或名字；`[]` 或非空集合表示群体，可无账号和名字。成员可嵌套但不能成环。同来源重放仅当新旧双方都显式提供非 `null` 集合时才合并成员，`[]` 不清空旧成员，不能在原子和群体间切换。

## Contact

`Entity`，继承 `Base`。这是人工整理的联系人档案，适合汇集别称和相关身份。姓名、别称、关联身份至少有一项；不同联系人可以关联同一身份。

- `base` `Parent<Base>`：承载联系人档案的来源；可省略取默认值，不会自动收集各身份的来源。
- `name` `Option<Token>`：整理使用的主名称；缺失时 `aliases` 或 `identities` 至少一项非空。建议把其他称呼放在别称中。
- `aliases` `Set<Token>`：其他称呼，如“道具师甲”；默认空集，不保序，不能用排列顺序指定主名称。
- `identities` `Set<Link<Identity>>`：与此联系人有关的身份，默认空集；建议只关联有依据的身份，不凭同名合并档案。
- `birthday` `Option<DateTime>`：生日，仅知月日可写 `--02-29`；未知可省略，建议不虚构出生年份。
- `relation` `Option<Token>`：档案中整理出的关系，如“合作伙伴”；未知可省略。建议与某条历史身份上的原始称谓分开记录。
- `is_self` `bool`：标记档案是否代表本人；省略为 `false`，全库至多一条为 `true`，不能用它代替姓名、别称或身份。

## Record

`Abstract`，继承 `Base`。为内容、帖子、邮件和聊天消息记录时间、署名、描述对象和标签。比如道具组写一篇演员专访，署名是道具组，描述对象是受访演员。

- `base` `Parent<Base>`：承载这条记录的来源；可省略取默认值，不能用作者身份的来源代替此层结构。
- `created` `Option<DateTime>`：本条记录产生的时间，如作品创作时间或消息发送时间；未知可省略。建议按已知精度写 `2024-02` 或 `2024-02-29T19:30+08:00`，不以导入时间补齐。
- `creator` `Option<Link<Identity>>`：当时署名的作者、发布者或发件人；未知可省略，不能指向 `Contact`。聊天消息有署名时，该身份必须是所在群体的直接成员。
- `subjects` `Set<Link<Contact>>`：记录所描述的联系人，默认空集；不是作者或收件人列表，不能填 `Identity` 引用。
- `tags` `Set<Token>`：本条记录的标签，默认空集，去重、不保序。用同一标签跨类型查询活动时间线；标签不沿正文、附件或回复关系传播。不为归类新建索引稿，见 `yapsb help guide tags`。

## Content

`Abstract`，继承 `Record`。`Link<Content>` 可以直接引用一篇 `Writing`、一个 `File` 或整个 `FileCollection`，不能指向内联成员、帖子或消息。每份内容独立建档，可在多次传递中复用。

- `record` `Parent<Record>`：内容自身的时间、署名、描述对象、标签与来源；可省略取默认值。建议与转发者及转发时间分开记录。
- `title` `Option<Text>`：内容本身的标题，如“第一幕道具表”；无题可省略，不是邮件主题或某次附带时的临时名称。

## File

`Entity`，继承 `Content`。表示一份能独立追溯、复用的文件。文件内容与来源证据可以相同，也可以不同，例如从一封邮件中提取的附件与邮件原文。

- `content` `Parent<Content>`：承载文件的标题及记录信息；可省略取默认值。标签放在 `content.record.tags`。
- `blob` `BlobId`：必填，引用 `put` 返回的完整原件键（64 位小写十六进制 SHA-256、一个点和 1 至 190 个 `[a-z0-9_-]` 字符）；不能填路径，也不会从 `Source.original` 自动补入。

## FileCollection

`Entity`，继承 `Content`。原材料本身是一个整体时，保留它的内部顺序和整体引用，例如同一份合同的逐页扫描件。整组可以作为附件。不要为某次活动、主题或整理批次另建集合；用标签组织独立实体，见 `yapsb help guide tags`。

- `content` `Parent<Content>`：承载整组文件的标题及记录信息；可省略取默认值，不替代各成员的标题。
- `entries` `List<FileEntry>`：必填且至少一项，按位置组织成员。位置可以不连续，不是排序后的下标；列表中不能直接放文件 ID。

## Writing

`Entity`，继承 `Content`。保存文字本身，既可以是一篇未发表的排练手记，也可以是一句聊天原话。多次发布可引用同一稿本。禁止为了导航新建索引 `Writing`；有独立原文、分析或考证的材料则应保留。

- `content` `Parent<Content>`：承载标题及记录信息，可省略取默认值。作者和创作时间在 `content.record`，不自动取自发布或通信记录。
- `body` `Markdown`：必填且不能只有空白。允许正文用 `entity:` 引用实体，用 `blob:` 引用原件，导入时可用 `file:` 绑定文件。保留原文的外部网址，不解析代码片段中的示例地址。不建议为分类添加内链，分类用 `Record.tags`。详见 `yapsb help guide import`。
- `updated` `Option<DateTime>`：稿件的修订时间；未知可省略，建议不把重放、转发或抓取时间当作修订时间。

## Post

`Entity`，继承 `Record`。主帖和每层回复都是独立的帖子，必须有正文或至少一个附件，也可两者兼有。同稿多发不合并线程。普通 `reply_to` 反链只列直接回复；用 `yapsb -C DIR thread ID` 从任一帖查看所在的完整线程。

- `record` `Parent<Record>`：本帖的记录信息，可省略取默认值，不自动沿用正文或父帖的署名、时间或标签。
- `body` `Option<Link<Writing>>`：本帖正文，指向稿本；只有附件时可省略。不能直接填正文文本或链接到另一帖。
- `attachments` `List<Link<Content>>`：按位置直接引用附带的文字、文件或文件集合，可重复，默认空列表；没有 `body` 时至少一项。
- `reply_to` `Option<Link<Post>>`：直接回复的父帖；省略或 `null` 表示主帖。不能回复自身或间接成环。沿父帖链推得根帖，不另存 `root`。
- `device` `Option<Token>`：发布使用的设备标识或名称；未知可省略，建议不以采集工具或导入设备替代。
- `location` `Option<Token>`：发布时记录的地点，如“排练厅”；未知可省略，建议不从作品中提到的地点推断。
- `reads` `Option<UInt>`：这次发布的阅读计数；未知可省略，`0` 表示已知读数为零。与点赞数一样，取值范围是 0 至 `i64::MAX`。
- `likes` `Option<UInt>`：这次发布的点赞计数；未知可省略，不要求与 `like_users` 长度相等。建议不要用不完整的名单反推总数。
- `like_users` `List<Link<Identity>>`：按资料中的顺序记录已知点赞身份，默认空列表；名单为空不代表无人点赞，不能填联系人 ID。

## Email

`Entity`，继承 `Record`。表示一封邮件，可只保存邮件头。发件人用继承的署名字段，收件、抄送和密送按邮件中的角色分开保留。

- `record` `Parent<Record>`：本封邮件的记录信息，可省略取默认值。用 `record.creator` 记录已知发件人。
- `message_id` `Option<Token>`：原邮件头的 `Message-ID`，如 `<rehearsal@example.invalid>`；缺失可省略。它不是库内实体 ID，也不代替来源键。
- `title` `Option<Text>`：邮件主题；未知可省略，原本为空的主题可写空串。建议不把整理时另拟的摘要当作原主题。
- `body` `Option<Link<Writing>>`：正文引用，没有正文可省略，即使也没有附件。邮件主题不必复制为正文标题。
- `attachments` `Set<Link<Content>>`：直接引用附带的文字、文件或文件集合，默认空集；相同链接去重，不保序。原附件名、重复次数和顺序须另从证据核对。
- `to` `List<Link<Identity>>`：依次记录直接收件人，默认空列表；不能用联系人档案或邮箱字符串直接代替身份引用。
- `cc` `List<Link<Identity>>`：依次记录抄送身份，默认空列表；建议保留原抄送角色，不并入直接收件人。
- `bcc` `List<Link<Identity>>`：依次记录已知密送身份，默认空列表；未见密送信息不代表没有密送，建议不推测名单。
- `reply_to` `Option<Link<Email>>`：指向本邮件直接回复的另一封邮件；无法确定目标时可省略。不能填邮件头字符串、回复地址或其他类型的消息。

## ChatMessage

`Entity`，继承 `Record`。表示一条发言或系统通知，有自己的来源。按 `group` 筛选消息，再按 `position` 升序排列，即为来源中的会话顺序。

- `record` `Parent<Record>`：本条消息的记录信息，可省略取默认值。署名可缺，已知时必须是所在群体的直接成员，仅为子群成员不够。
- `contents` `List<Link<Content>>`：必填且至少一项，按消息内顺序直接引用文字、文件或文件集合，可交错、重复；内容位置与消息在会话中的 `position` 无关。
- `group` `Link<Identity>`：必填，指向本条消息所属的群体身份（`members` 非 `null`），不能指向原子身份。群体不内嵌消息列表。
- `position` `Token`：必填，组内唯一。将来源的有符号 64 位整数位置加 `2^63`，转为十进制字符串并在左侧补零至 20 位，如 `-1` 为 `09223372036854775807`，`0` 为 `09223372036854775808`。不能直接填数字或带符号的原位置。
- `is_system` `Option<bool>`：标记是否为系统消息；`true` 表示系统消息，`false` 表示非系统消息，缺失表示未知。系统消息也不能免除内容和归属校验。
- `reply_to` `Option<Link<ChatMessage>>`：直接回复的消息；没有明确回复目标时可省略。目标必须与本条消息有相同的 `group`，即使两个群体成员相同也不能跨组回复。
