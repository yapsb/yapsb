import { markdown } from './markdown.js';
import { previewButton, reference } from './original.js';

function read(text, ctx) {
  const { el, entity } = ctx;
  return markdown(text, { el, entity, resource(key, label) {
    if (ctx.preview) {
      const entry = reference(key,ctx.id,label || '正文原件');
      return previewButton(ctx,[entry],0,`${entry.title} · ${entry.extension.toUpperCase()}`);
    }
    const badge = el('span','view-badge',`${label || '原件'} · ${key.split('.')[1].toUpperCase()}`);
    badge.title = `原件引用（未加载） ${key}`;
    return badge;
  } });
}

export const markdownField = {
  id:'yapsb.markdown', title:'Markdown', kind:['Text'], field:'Writing.body',
  render:ctx => read(ctx.value,ctx),
};

export const writingBody = {
  id:'yapsb.body', title:'文章正文', target:'Writing', auto:true,
  select:{ body:{ field:'Writing.body', valueRenderer:markdownField.id } },
  render:({ el, field }) => {
    const body = el('div','yapsb-body');
    body.append(field('body'));
    return body;
  },
};

export const writing = {
  id:'yapsb.article', title:'文章卡片', target:'Writing',
  select:{ title:'Content.title', date:'Record.created', ...writingBody.select },
  render({ el, raw, field }) {
    const article = el('article','yapsb-article');
    for (const [name,tag] of [['title','h2'],['date','small']]) {
      if (raw(name) == null) continue;
      const line = el(tag);
      line.append(field(name));
      article.append(line);
    }
    article.append(field('body'));
    return article;
  },
  detail({ data },ctx) {
    const section = ctx.el('section','yapsb-reader');
    if (data.content.title) section.append(ctx.el('h2','',data.content.title));
    section.append(read(data.body,ctx));
    return section;
  },
};
