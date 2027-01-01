export const identity = {
  id:'yapsb.identity', title:'身份名称', target:'Identity', auto:true,
  select:{ name:'Identity.name', account:'Identity.value' },
  render({ el, raw, field }) {
    const label = el('strong','yapsb-identity');
    label.append(raw('name') ? field('name') : raw('account') ? field('account') : '匿名');
    return label;
  },
};

// Only expand members when this label is explicitly chosen. Never infer a
// person's identity or replace a named room with its participants.
export const roomLabel = {
  id:'yapsb.room-label', title:'会话名称或成员', target:'Identity',
  select:{ ...identity.select, members:{ field:'Identity.members[].identity', renderer:identity.id, limit:5 } },
  render(ctx) {
    if (ctx.raw('name') || ctx.raw('account') || !ctx.raw('members')?.items.length) return identity.render(ctx);
    const names = ctx.el('span','yapsb-members');
    names.append(ctx.field('members'));
    return names;
  },
};

// The same template handles mixed groups and the remaining time ranges.
// The host resolves the projection against the active axes, never row values.
export const byCreator = {
  id:'yapsb.by-creator', title:'署名 · 时间 · 数量', group:true,
  tree:{ use:'row', children:[
    { use:'stack', children:[
      { field:'Record.creator', as:'creator', renderer:identity.id },
      { field:'Record.created', as:'created' },
    ] },
    { field:'$count', as:'count', valueRenderer:'sb.badge' },
  ] },
};

export const conversation = {
  id:'yapsb.conversation', title:'会话 · 消息数', group:true, axis:'ChatMessage.group',
  select:{ room:{ field:'ChatMessage.group', renderer:identity.id }, count:'$count' },
  render({ el, field }) {
    const line = el('span','yapsb-conversation');
    const total = el('span','view-badge');
    total.append(field('count'),' 条');
    line.append(field('room'),total);
    return line;
  },
};

// One unfiltered expansion owns order and multiplicity. Typed expansions are
// normal, visible Select entries on the same request, not per-message fetches.
export function messageBubble(embeds = []) {
  const contents = { field:'ChatMessage.contents', limit:12 };
  const extras = Object.fromEntries(embeds.map(({ target, id }) =>
    [target,{ ...contents, class:target, renderer:id }]));
  return {
    id:'yapsb.bubble', title:'消息气泡', target:'ChatMessage',
    select:{
      sender:{ field:'Record.creator', renderer:identity.id },
      date:'Record.created', system:'ChatMessage.is_system', reply:'ChatMessage.reply_to',
      parts:{ ...contents, renderer:'sb.auto' },
      ...extras,
    },
    render({ el, raw, field }) {
      const row = el('div','yapsb-message');
      const meta = el('div','yapsb-byline');
      if (raw('system')) meta.append(el('span','view-badge','系统消息'));
      if (raw('sender')) meta.append(field('sender'));
      if (raw('date')) meta.append(field('date'));
      if (raw('reply')) meta.append('回复 ',field('reply'));
      const bubble = el('div','yapsb-bubble');
      bubble.append(field('parts',Object.keys(extras)));
      row.append(meta,bubble);
      return row;
    },
  };
}
