// Optional static host. See assemble.mjs for a trusted entry point.
import { createExplorer } from '../explorer.js';
import { createViews } from '../render.js';
import { createPreview } from '../preview.js';
import { imageViewer, textViewer, audioViewer, videoViewer } from '../media.js';
import { markdownField, writing, writingBody } from './writing.js';
import { file, collection, fileReference, thumbnailField, mediaCard } from './files.js';
import { originalReader, sourceOriginal } from './original.js';
import { identity, roomLabel, byCreator, conversation, messageBubble } from './messages.js';

export function createRenderers({ thumbnails = false } = {}) {
  const embeds = [writingBody, file, collection];
  const renderers = [identity, roomLabel, markdownField, writing, ...embeds, conversation, byCreator, messageBubble(embeds), fileReference];
  if (thumbnails) renderers.push(thumbnailField, mediaCard);
  return renderers;
}

const icons = {
  ChatMessage:'M6 4h12a3 3 0 0 1 3 3v8a3 3 0 0 1-3 3H9l-6 4V7a3 3 0 0 1 3-3ZM7 9h10M7 13h6',
  Writing:'M5 3h14a1 1 0 0 1 1 1v16a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1ZM8 8h8m-8 4h8m-8 4h5',
  File:'M6 3h8l5 5v12a1 1 0 0 1-1 1H6a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1ZM14 3v6h5',
  FileCollection:'M3 6a2 2 0 0 1 2-2h5l2 3h7a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2zM3 10h18',
  Gallery:'M5 4h14a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2ZM3 17l5-5 4 4 4-5 5 6M16 8a1 1 0 1 1-2 0 1 1 0 0 1 2 0',
  Identity:'M16 8a4 4 0 1 1-8 0 4 4 0 0 1 8 0ZM4 21v-2c0-6 16-6 16 0v2',
  Email:'M3 5h18v14H3zM3 6l9 7 9-7',
};

export function mount({ readOriginal, extraViewers = [], thumbnail, nativeMedia } = {}) {
  const viewers = [textViewer,imageViewer,audioViewer,videoViewer,...extraViewers];
  return createExplorer({ brand:'YapSB', icons, thumbnail,
    renderers:createRenderers({ thumbnails:!!thumbnail }),
    preview:createPreview({ read:originalReader(readOriginal), viewers, nativeMedia }),
    views:createViews({ fields:{ 'Source.original':{ render:sourceOriginal } } }),
    names:{ Base:'全部资料', Record:'记录', Post:'帖子', Contact:'联系人', Email:'邮件',
      ChatMessage:'消息', Identity:'身份', Writing:'文章', File:'文件', FileCollection:'文件集合', Content:'内容' },
    words:{ title:'标题',created:'时间',creator:'署名',body:'正文',blob:'原件键',entries:'成员',
      contents:'内容',group:'会话',position:'位置',name:'名称',value:'账号',is_system:'系统消息',reply_to:'回复对象',
      tags:'标签',subjects:'描述对象',sources:'来源',updated:'修订时间',attachments:'附件' },
  });
}
