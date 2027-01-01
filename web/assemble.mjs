// Optional static host. Never write into a checkout
// or an existing site. Only allowlisted static files enter the new directory.
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const base = resolve(process.env.STUFFBASE_WEB ?? join(here,'../../stuffbase-web'),'public');
const modules = ['browse','buckets','cards','explorer','fields','format','media','navigation','presentation','preview','relations','render','saved','select','shell','state','table'];
const styles = ['buckets','cards','library','preview','saved','select','style','table'];
export function assemble(dir,{ pdfjs = process.env.PDFJS_DIST, demo = false, gateway = false, thumbnails = false, nativeMedia = false } = {}) {
  if (demo && gateway) throw Error('演示与网关模式不能同时启用');
  if (thumbnails && !gateway) throw Error('缩略图需要显式启用 --gateway');
  if (nativeMedia && !gateway) throw Error('原生资源需要显式启用 --gateway');
  if (nativeMedia && !readFileSync(join(base,'media.js'),'utf8').includes('export function nativeThumbnails('))
    throw Error('请使用支持原生资源的 Stuffbase Web');
  const html = readFileSync(join(base,'index.html'),'utf8');
  const entry = '<script type="module" src="./start.js"></script>';
  if (!html.includes(entry)) throw Error('请核对 Stuffbase Web 入口版本');
  if (pdfjs) {
    const pkg = JSON.parse(readFileSync(join(pdfjs,'package.json'),'utf8'));
    if (pkg.name !== 'pdfjs-dist' || pkg.version !== '6.5.438') throw Error('需要已核对的 pdfjs-dist@6.5.438');
  }
  mkdirSync(dir,{ mode:0o700 });
  for (const file of [...modules.map(m=>m+'.js'), ...styles.map(m=>m+'.css')])
    copyFileSync(join(base,file),join(dir,file));
  mkdirSync(join(dir,'yapsb'));
  for (const file of ['start.js','writing.js','files.js','messages.js','markdown.js','original.js','views.css'])
    copyFileSync(join(here,file),join(dir,'yapsb',file));
  const bootstrap = ["import { mount } from './start.js';"];
  if (nativeMedia) bootstrap.push("import { nativeMedia } from './gateway.js';");
  if (thumbnails) {
    copyFileSync(join(base,'thumbnail.css'),join(dir,'thumbnail.css'));
    if (nativeMedia) bootstrap.push("import { nativeThumbnails } from '../media.js';");
    else {
      copyFileSync(join(base,'thumbnail.js'),join(dir,'thumbnail.js'));
      bootstrap.push("import { createThumbnails } from '../thumbnail.js';",
        "import { readThumbnail } from './gateway.js';");
    }
  }
  if (demo || gateway) {
    const provider = demo ? 'demo-source.js' : 'gateway.js';
    copyFileSync(join(here,provider),join(dir,'yapsb',provider));
    bootstrap.push(`import { readOriginal } from './${provider}';`);
  }
  if (pdfjs) {
    copyFileSync(join(base,'pdf.js'),join(dir,'pdf.js'));
    for (const file of ['pdf.mjs','pdf.worker.mjs'])
      copyFileSync(join(pdfjs,'legacy/build',file),join(dir,file));
    copyFileSync(join(pdfjs,'LICENSE'),join(dir,'pdfjs-LICENSE'));
    bootstrap.push("import { pdfViewer } from '../pdf.js';");
  }
  const options = [];
  if (demo || gateway) options.push('readOriginal');
  if (nativeMedia) options.push('nativeMedia');
  if (thumbnails) options.push(nativeMedia ? 'thumbnail:nativeThumbnails(nativeMedia)' : 'thumbnail:createThumbnails({read:readThumbnail})');
  if (pdfjs) options.push('extraViewers:[pdfViewer]');
  bootstrap.push(`mount({ ${options.join(', ')} });`);
  writeFileSync(join(dir,'yapsb/entry.js'),bootstrap.join('\n')+'\n');
  writeFileSync(join(dir,'index.html'),html.replace(entry,
    (thumbnails ? '<link rel="stylesheet" href="./thumbnail.css" />\n    ' : '') +
    '<link rel="stylesheet" href="./preview.css" />\n    <link rel="stylesheet" href="./yapsb/views.css" />\n    <script type="module" src="./yapsb/entry.js"></script>'));
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const args = process.argv.slice(2);
  const gateway = args[0] === '--gateway';
  if (gateway) args.shift();
  const thumbnails = args[0] === '--thumbnails';
  if (thumbnails) args.shift();
  const nativeMedia = args[0] === '--native-media';
  if (nativeMedia) args.shift();
  if (args.length !== 1 || !args[0] || args[0].startsWith('-'))
    throw Error('用法：node web/assemble.mjs [--gateway [--thumbnails] [--native-media]] NEW_STATIC_DIRECTORY');
  assemble(resolve(args[0]),{ gateway,thumbnails,nativeMedia });
}
