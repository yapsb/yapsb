import { reference as resource, previewButton } from './original.js';
import { imageViewer, videoViewer, audioViewer } from '../media.js';

// Only these two domain fields have stable, addressable slots. In particular
// a Source.original on a File is not the same thing as that File's blob.
function reference(key,id,title,position) {
  return { ...resource(key,id,title,position), slot:position == null ? 'file' : 'entry' };
}

function cover(ctx, entry, open) {
  if (!ctx.thumbnail) return;
  const kind = [[imageViewer,'image'],[videoViewer,'video'],[audioViewer,'audio']]
    .find(([viewer]) => viewer.extensions.includes(entry.extension))?.[1]
    ?? (entry.extension === 'pdf' ? 'pdf' : null);
  if (kind) return ctx.thumbnail({ ...entry, kind },open);
}

function placeholder(ctx,entry) {
  const face = ctx.el('span','yapsb-document');
  face.append(ctx.el('strong','',entry.extension.toUpperCase()));
  if (ctx.preview) face.append(previewButton(ctx,[entry]));
  return face;
}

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

// Explicitly opt in. Old views and ordinary file cards stay metadata-only.
export const thumbnailField = {
  id:'yapsb.thumbnail', title:'媒体缩略图', kind:['Token'], field:'File.blob',
  render(ctx) {
    const entry = reference(ctx.value,ctx.id);
    return cover(ctx,entry) ?? fileLabel(ctx,[entry],0);
  },
};

export const mediaCard = {
  id:'yapsb.media', title:'媒体卡片', target:'File',
  select:{ blob:{ field:'File.blob',valueRenderer:thumbnailField.id }, title:'Content.title' },
  render(ctx) {
    const card = ctx.el('div','yapsb-media');
    const entry = reference(ctx.raw('blob'),ctx.id,ctx.raw('title'));
    if (ctx.format('blob') === thumbnailField.id) card.append(cover(ctx,entry) ?? placeholder(ctx,entry));
    else card.append(ctx.field('blob'));
    card.append(ctx.raw('title') ? ctx.field('title') : entry.title);
    return card;
  },
};

export const file = {
  id:'yapsb.file', title:'文件卡片', target:'File', auto:true,
  select:{ title:'Content.title', blob:'File.blob' },
  render(ctx) {
    if (ctx.format?.('blob')) return mediaCard.render(ctx);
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
    if (ctx.thumbnail) {
      const toggle = el('button','yapsb-preview','显示缩略图');
      toggle.type = 'button';
      toggle.setAttribute('aria-pressed','false');
      toggle.onclick = () => {
        const visible = list.classList.toggle('is-gallery');
        toggle.textContent = visible ? '返回清单' : '显示缩略图';
        toggle.setAttribute('aria-pressed',String(visible));
        if (visible && !list.dataset.mounted) {
          list.dataset.mounted = 'true';
          entries.forEach((entry,i) => {
            const image = cover(ctx,entry,()=>ctx.preview(entries,i));
            if (image) list.children[i].prepend(image);
          });
        }
      };
      section.append(toggle);
    }
    for (const [i,{ position }] of entries.entries()) {
      const line = el('li');
      line.append(el('code','',position),fileLabel(ctx,entries,i));
      list.append(line);
    }
    section.append(list);
    return section;
  },
};
