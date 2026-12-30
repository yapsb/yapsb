// Optional static host. See assemble.mjs for a trusted entry point.
import { createExplorer } from '../explorer.js';
import { createViews } from '../render.js';
import { createPreview } from '../preview.js';
import { imageViewer, textViewer, audioViewer, videoViewer } from '../media.js';
import { navigation } from '../navigation.js';
import { initial } from '../state.js';
import { markdownField, writing, writingBody } from './writing.js';
import { file, collection, fileReference } from './files.js';
import { originalReader, sourceOriginal } from './original.js';
import { identity, conversation, messageBubble } from './messages.js';

const embeds = [writingBody, file, collection];
const bubble = messageBubble(embeds);
const renderers = [identity, markdownField, writing, ...embeds, conversation, bubble, fileReference];

export function mount({ readOriginal, extraViewers = [] } = {}) {
  const viewers = [textViewer,imageViewer,audioViewer,videoViewer,...extraViewers];
  return createExplorer({ brand:'YapSB', renderers,
    preview:createPreview({ read:originalReader(readOriginal), viewers }),
    views:createViews({ fields:{ 'Source.original':{ render:sourceOriginal } } }),
    names:{ ChatMessage:'消息', Identity:'身份', Writing:'文章', File:'文件', FileCollection:'文件集合', Content:'内容' },
    words:{ title:'标题',created:'时间',creator:'署名',body:'正文',blob:'原件键',entries:'成员',
      contents:'内容',group:'会话',position:'位置',name:'名称',value:'账号',is_system:'系统消息',reply_to:'回复对象' },
    navigation: presets,
  });
}

function presets(ctx) {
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
    links.push([`view-${type}`,title,grouped ? 'group' : 'list',state]);
  }
  for (const config of [['按会话浏览',bubble,true],['文章',writing],['文件',file],['整组文件',collection]]) {
    // An older model must still be browsable even when a preset cannot compile.
    try { preset(...config); } catch { /* omit only this preset */ }
  }
  return navigation(ctx,links,(s,preset) => s.class === preset.class &&
    s.presentation?.record?.renderer === preset.presentation.record.renderer);
}
