// Optional static host. See assemble.mjs for a trusted entry point.
import { createExplorer } from '../explorer.js';
import { createViews } from '../render.js';
import { createPreview } from '../preview.js';
import { imageViewer, textViewer, audioViewer, videoViewer } from '../media.js';
import { navigation } from '../navigation.js';
import { initial } from '../state.js';
import { markdownField, writing, writingBody } from './writing.js';
import { file, collection, fileReference, thumbnailField, mediaCard } from './files.js';
import { originalReader, sourceOriginal } from './original.js';
import { identity, byCreator, conversation, messageBubble } from './messages.js';

const embeds = [writingBody, file, collection];
const bubble = messageBubble(embeds);
const renderers = [identity, markdownField, writing, ...embeds, conversation, byCreator, bubble, fileReference];
const icons = {
  ChatMessage:'M6 4h12a3 3 0 0 1 3 3v8a3 3 0 0 1-3 3H9l-6 4V7a3 3 0 0 1 3-3ZM7 9h10M7 13h6',
  Writing:'M5 3h14a1 1 0 0 1 1 1v16a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1ZM8 8h8m-8 4h8m-8 4h5',
  File:'M6 3h8l5 5v12a1 1 0 0 1-1 1H6a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1ZM14 3v6h5',
  FileCollection:'M3 6a2 2 0 0 1 2-2h5l2 3h7a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2zM3 10h18',
  Gallery:'M5 4h14a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2ZM3 17l5-5 4 4 4-5 5 6M16 8a1 1 0 1 1-2 0 1 1 0 0 1 2 0',
  Identity:'M16 8a4 4 0 1 1-8 0 4 4 0 0 1 8 0ZM4 21v-2c0-6 16-6 16 0v2',
  Email:'M3 5h18v14H3zM3 6l9 7 9-7',
};

export function mount({ readOriginal, extraViewers = [], thumbnail } = {}) {
  const viewers = [textViewer,imageViewer,audioViewer,videoViewer,...extraViewers];
  return createExplorer({ brand:'YapSB', icons, thumbnail,
    renderers:thumbnail ? [...renderers,thumbnailField,mediaCard] : renderers,
    preview:createPreview({ read:originalReader(readOriginal), viewers }),
    views:createViews({ fields:{ 'Source.original':{ render:sourceOriginal } } }),
    names:{ Base:'全部资料', Record:'记录', Post:'帖子', Contact:'联系人', Email:'邮件',
      ChatMessage:'消息', Identity:'身份', Writing:'文章', File:'文件', FileCollection:'文件集合', Content:'内容' },
    words:{ title:'标题',created:'时间',creator:'署名',body:'正文',blob:'原件键',entries:'成员',
      contents:'内容',group:'会话',position:'位置',name:'名称',value:'账号',is_system:'系统消息',reply_to:'回复对象',
      tags:'标签',subjects:'描述对象',sources:'来源',updated:'修订时间',attachments:'附件' },
    navigation: ctx=>presets(ctx,!!thumbnail),
  });
}

function presets(ctx,thumbnails) {
  const { model, presentation:views } = ctx;
  const links = [];
  function preset(title, renderer, grouped = false) {
    const type = renderer.target;
    if (!model.select || !model.classes.some(c => c.name === type)) return;
    const state = initial(model,type);
    const record = views.compile(renderer.id,{ type });
    state.select = record.select;
    state.presentation = { record:record.node };
    if (grouped) {
      state.groups = [conversation.axis];
      const group = views.compile(conversation.id,{ type, group:state.groups });
      state.groupSelect = group.select;
      state.groupSort = [{ field:model.sizeKey, dir:'desc' }];
      state.sort = [{ field:'ChatMessage.position', dir:'asc' }];
      state.presentation.group = group.node;
    }
    const gallery = renderer === mediaCard;
    if (gallery) state.layout = 'grid';
    const glyph = gallery ? 'Gallery' : type;
    links.push([`view-${glyph}`,title,glyph,state]);
  }
  const configs = [['按会话浏览',bubble,true],['文章',writing],['文件',file],['整组文件',collection]];
  if (thumbnails) configs.push(['文件画廊',mediaCard]);
  for (const config of configs) {
    // An older model must still be browsable even when a preset cannot compile.
    try { preset(...config); } catch { /* omit only this preset */ }
  }
  return navigation(ctx,links,(s,preset) => s.class === preset.class &&
    s.presentation?.record?.renderer === preset.presentation.record.renderer);
}
