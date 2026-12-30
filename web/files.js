import { reference, previewButton } from './original.js';

function fileLabel(ctx, entries, index, title) {
  const { el } = ctx;
  const entry = entries[index];
  const card = el('span','yapsb-file');
  const badge = el('span','yapsb-ext',entry.extension.toUpperCase());
  badge.title = entry.key;
  card.append(badge,title || el('span','',entry.title));
  if (!ctx.preview) return card;
  const wrap = el('span','yapsb-file-action');
  wrap.append(card,previewButton(ctx,entries,index));
  return wrap;
}

export const fileReference = {
  id:'yapsb.preview', title:'文件预览', kind:['Token'], field:'File.blob',
  render(ctx) {
    return fileLabel(ctx,[reference(ctx.value,ctx.id)],0);
  },
};

export const file = {
  id:'yapsb.file', title:'文件卡片', target:'File', auto:true,
  select:{ title:'Content.title', blob:'File.blob' },
  render(ctx) {
    const title = ctx.raw('title');
    return fileLabel(ctx,[reference(ctx.raw('blob'),ctx.id,title)],0,title && ctx.field('title'));
  },
  detail:({ data },ctx) => fileLabel(ctx,[reference(data.blob,ctx.id,data.content.title)],0),
};

export const collection = {
  id:'yapsb.collection', title:'整组文件', target:'FileCollection', auto:true,
  select:{ title:'Content.title', count:'FileCollection.entries.count' },
  render({ el, raw, field }) {
    const card = el('span','yapsb-file');
    const count = el('span','view-badge');
    count.append(field('count'),' 项');
    card.append(count,raw('title') ? field('title') : '文件集合');
    return card;
  },
  detail({ data },ctx) {
    const { el } = ctx;
    const section = el('section','yapsb-reader');
    section.append(el('h2','',data.content.title || '文件集合'));
    const list = el('ol','yapsb-entries');
    const entries = data.entries.positioned
      ? data.entries.positioned.map(({ value, position }) => reference(value.blob,ctx.id,value.title,position))
      : data.entries.map((value,i) => reference(value.blob,ctx.id,value.title,String(i)));
    for (const [i,{ position }] of entries.entries()) {
      const line = el('li');
      line.append(el('code','',position),fileLabel(ctx,entries,i));
      list.append(line);
    }
    section.append(list);
    return section;
  },
};
