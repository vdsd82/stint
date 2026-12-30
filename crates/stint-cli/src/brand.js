// What a page shows of its brand. `shown` is what hidden.js returns, and
// `styles` what brand.rs worked out, with elements by place in tree order.
(styles) => {
  const {text, isRemoved} = shown;
  const all = (s, root=document) => Array.from(root.querySelectorAll(s));
  const whole = address => { try { return new URL(address, document.baseURI).href; } catch { return null; } };
  const attr = (el, name) => (el?.getAttribute(name) ?? '').trim();
  const meta = (...names) => {
    for (const name of names) for (const el of all('meta[content]'))
      if ((attr(el,'property') || attr(el,'name')).toLowerCase()===name && attr(el,'content')) return attr(el,'content');
    return null;
  };
  const page = new URL(document.URL);
  // `example` of www.example.co.uk.
  const labels = page.hostname.replace(/^www\./,'').split('.');
  const label = (labels.length>2 && /^(co|com|org|net|gov|ac|edu)$/.test(labels.at(-2)) ? labels.at(-3) : labels.at(-2)) ?? labels[0];
  const bare = s => (s ?? '').toLowerCase().replace(/[^\p{L}\p{N}]/gu,'');

  // What the page says of the company, as JSON-LD.
  const nodes = [];
  const gather = (node, depth) => {
    if (!node || typeof node!=='object' || depth>8 || nodes.length>500) return;
    if (Array.isArray(node)) return node.forEach(one => gather(one, depth+1));
    nodes.push(node);
    Object.values(node).forEach(one => gather(one, depth+1));
  };
  for (const el of all('script[type="application/ld+json" i]')) try { gather(JSON.parse(el.textContent), 0); } catch {}
  const types = node => [node['@type']].flat().filter(type => typeof type==='string').map(type => type.replace(/^.*[/:]/,''));
  const first = value => { const one=[value].flat()[0]; return typeof one==='string' ? one.trim() || null : typeof one==='number' ? String(one) : null; };
  const isCompany = node => types(node).some(type => /Organization$|Business$|^(Corporation|NGO|Airline|Store|Restaurant|Hotel|LibrarySystem|Brand)$/.test(type));
  const companies = nodes.filter(node => isCompany(node) && first(node.name));
  const fits = node => {
    const name = bare(first(node.name)), home = first(node.url);
    let same = false;
    try { same = new URL(home, page).hostname.replace(/^www\./,'')===page.hostname.replace(/^www\./,''); } catch {}
    return (home && same ? 4 : 0) + (name && (bare(label).includes(name) || name.includes(bare(label))) ? 3 : 0) + (node.logo ? 1 : 0) + (node.sameAs ? 1 : 0);
  };
  const company = companies.map(node => [fits(node), node]).filter(([fit]) => fit>1).sort((a,b) => b[0]-a[0])[0]?.[1] ?? {};

  const titled = document.title.split(/\s+[|\-–—:·•]\s+|:\s+/).map(part => part.trim()).filter(Boolean);
  // The company's name without what the law adds to it.
  const plain = name => name?.replace(/,?\s+(inc|llc|ltd|limited|corp|corporation|gmbh|plc|s\.?a|b\.?v|pvt\.? ltd)\.?$/i,'') ?? null;
  const name = plain(first(company.name)) ?? meta('og:site_name','application-name','apple-mobile-web-app-title')
    ?? titled.find(part => bare(part)===bare(label)) ?? label;

  // Colors, as [red, green, blue, alpha] from 0 to 1.
  const color = value => {
    value = (value ?? '').trim().toLowerCase();
    const hex = /^#([\da-f]{3,8})$/.exec(value)?.[1];
    if (hex) {
      const parts = hex.length<5 ? [...hex].map(c => c+c) : hex.match(/../g);
      const read = parts.map(part => parseInt(part,16)/255);
      return read.length<3 ? null : [read[0],read[1],read[2],read[3] ?? 1];
    }
    const [, kind, inside] = /^([a-z]+)\((.*)\)$/.exec(value) ?? [];
    if (!kind) return null;
    const words = inside.split(/[\s,/]+/).filter(Boolean);
    const space = kind==='color' ? words.shift() : kind;
    const read = (word, of=1) => word===undefined || word==='none' ? 0 : word.endsWith('%') ? parseFloat(word)/100*of : parseFloat(word);
    const alpha = words[3]===undefined ? 1 : read(words[3]);
    const [a,b,c] = words;
    const turn = angle => read(angle,360)*Math.PI/180;
    const bend = v => v<=0.0031308 ? 12.92*v : 1.055*v**(1/2.4)-0.055;
    const okay = (L,A,B) => {
      const l=(L+0.3963377774*A+0.2158037573*B)**3, m=(L-0.1055613458*A-0.0638541728*B)**3, s=(L-0.0894841775*A-1.291485548*B)**3;
      return [4.0767416621*l-3.3077115913*m+0.2309699292*s, -1.2684380046*l+2.6097574011*m-0.3413193965*s, -0.0041960863*l-0.7034186147*m+1.707614701*s].map(bend);
    };
    const lab = (L,A,B) => {
      const y=(L+16)/116, x=y+A/500, z=y-B/200;
      const open = t => t**3>216/24389 ? t**3 : (116*t-16)*27/24389;
      const [X,Y,Z] = [0.96429568*open(x), open(y), 0.8251046*open(z)];
      return [3.1341359*X-1.6172206*Y-0.4906609*Z, -0.9787954*X+1.9161415*Y+0.0334540*Z, 0.0719453*X-0.2289914*Y+1.4052427*Z].map(bend);
    };
    let rgb = null;
    if (space==='rgb' || space==='rgba') rgb = [a,b,c].map(word => read(word,255)/255);
    else if (space==='srgb') rgb = [a,b,c].map(word => read(word));
    else if (space==='hsl' || space==='hsla') {
      const h=read(a,360), s=parseFloat(b)/100, l=parseFloat(c)/100;
      rgb = [0,8,4].map(n => { const k=(n+h/30)%12; return l-s*Math.min(l,1-l)*Math.max(-1,Math.min(k-3,9-k,1)); });
    } else if (space==='oklab') rgb = okay(read(a), read(b,0.4), read(c,0.4));
    else if (space==='oklch') rgb = okay(read(a), read(b,0.4)*Math.cos(turn(c)), read(b,0.4)*Math.sin(turn(c)));
    else if (space==='lab') rgb = lab(read(a,100), read(b,125), read(c,125));
    else if (space==='lch') rgb = lab(read(a,100), read(b,150)*Math.cos(turn(c)), read(b,150)*Math.sin(turn(c)));
    if (!rgb || rgb.some(Number.isNaN) || Number.isNaN(alpha)) return null;
    return [...rgb.map(v => Math.min(1,Math.max(0,v))), alpha];
  };
  const hex = value => {
    const read = color(value);
    // One that is mostly see-through looks like what is behind it.
    return !read || read[3]<0.5 ? null : '#'+read.slice(0,3).map(v => Math.round(v*255).toString(16).padStart(2,'0')).join('');
  };
  // How much of a color there is in it: none in grays.
  const vivid = value => { const read=color(value); return read ? Math.max(...read.slice(0,3))-Math.min(...read.slice(0,3)) : 0; };
  const light = value => { const [r,g,b]=color(value); return 0.2126*r+0.7152*g+0.0722*b; };

  // Styles give sums as they were written: work out those in pixels alone.
  const lengths = value => {
    if (!value?.includes('calc(')) return value;
    const sum = source => {
      const parts = source.match(/\d*\.?\d+(?:e[+-]?\d+)?|[-+*/()]/gi) ?? [];
      let at = 0;
      const one = () => {
        const part = parts[at++];
        if (part==='-') return -one();
        if (part==='(') { const inside=added(); at++; return inside; }
        return Number(part);
      };
      const times = () => { let v=one(); while (parts[at]==='*' || parts[at]==='/') v = parts[at++]==='*' ? v*one() : v/one(); return v; };
      const added = () => { let v=times(); while (parts[at]==='+' || parts[at]==='-') v = parts[at++]==='+' ? v+times() : v-times(); return v; };
      return added();
    };
    const inside = value.replace(/calc/g,'').replace(/px\b/g,'');
    if (/[^\d\s.e+\-*/()]/i.test(inside)) return value;
    const worked = sum(inside);
    return Number.isFinite(worked) ? `${Math.round(worked*1000)/1000}px` : value;
  };
  const anchors = all('a[href]').map(el => {
    let to = null;
    try { to = new URL(attr(el,'href'), document.baseURI); } catch {}
    return {el, to, said:text(el)};
  });
  const places = all('*');
  const kinds = {};
  for (const [place, kind, told] of styles.elements) {
    const el = places[place];
    if (!el) continue;
    const css = Object.fromEntries(styles.told.map((name,i) => [name,lengths(told[i])]));
    (kinds[kind] ??= []).push({el, css});
  }
  const speaking = kind => (kinds[kind] ?? []).filter(({el}) => text(el) || attr(el,'value'));

  const families = value => (value ?? '').match(/"[^"]*"|'[^']*'|[^,]+/g)?.map(one => one.trim().replace(/^["']|["']$/g,'')).filter(Boolean) ?? [];
  const typed = css => {
    const [fontFamily=null, ...fontFallbacks] = families(css['font-family']);
    return {fontFamily, fontFallbacks, fontSize:css['font-size'], fontWeight:css['font-weight'], lineHeight:css['line-height'],
      letterSpacing:css['letter-spacing'], color:hex(css.color)};
  };
  // The look most elements of a kind have, and the first of those that do.
  const usual = found => {
    const looks = new Map();
    for (const one of found) {
      const key = JSON.stringify(typed(one.css));
      looks.set(key, {css:one.css, count:(looks.get(key)?.count ?? 0)+1});
    }
    return [...looks.values()].sort((a,b) => b.count-a.count)[0]?.css;
  };
  const typography = {};
  for (const kind of ['h1','h2','h3','h4','p']) {
    const css = usual(speaking(kind));
    if (css) typography[kind] = typed(css);
  }

  const looks = new Map();
  speaking('button').forEach(({css}) => {
    const background = hex(css['background-color']);
    const border = parseFloat(css['border-top-width'])>0 && css['border-top-style']!=='none' ? hex(css['border-top-color']) : null;
    if (!background && !border) return;
    const key = [background,hex(css.color),border,css['border-top-left-radius']].join();
    const known = looks.get(key);
    if (known) known.count++;
    else looks.set(key, {count:1, vivid:background ? vivid(background) : 0, look:{background, ...typed(css), border,
      borderWidth:border && css['border-top-width'], borderRadius:css['border-top-left-radius'],
      padding:['top','right','bottom','left'].map(side => css['padding-'+side]).join(' '),
      boxShadow:css['box-shadow']==='none' ? null : css['box-shadow'], textTransform:css['text-transform']==='none' ? null : css['text-transform']}});
  });
  const body = kinds.body?.[0]?.css ?? {}, root = kinds.html?.[0]?.css ?? {};
  // Many paint what is around the content instead of the body.
  const content = document.querySelector('h1') ?? document.querySelector('main') ?? document.querySelector('p');
  const wrap = content && (kinds.wrap ?? []).find(({el, css}) => el.contains(content) && el.contains(document.querySelector('p')) && hex(css['background-color']));
  const background = hex(wrap?.css['background-color']) ?? hex(body['background-color']) ?? hex(root['background-color']) ?? '#ffffff';
  // A filled button in a color of its own is what a page wants pressed.
  const weight = ({look, vivid, count}) => (vivid>0.15 ? 100 : 0) + (look.background && look.background!==background ? 50 : 0) + Math.min(count,20);
  const buttons = [...looks.values()].sort((a,b) => weight(b)-weight(a)).map(({look}) => look);
  // Links in the text first: those of a menu often look like it.
  const linked = speaking('a').filter(({css}) => hex(css.color) && hex(css.color)!==background);
  const inText = linked.filter(({el}) => el.closest('p,li p,article'));
  const link = usual(inText.length ? inText : linked);

  const counted = new Map();
  const add = (value, count, source) => {
    const key = hex(value);
    if (!key) return;
    const known = counted.get(key) ?? {hex:key, count:0, sources:[]};
    known.count += count;
    if (!known.sources.includes(source)) known.sources.push(source);
    counted.set(key, known);
  };
  for (const [value, [behind, said]] of Object.entries(styles.colors)) {
    if (behind) add(value, behind, 'background');
    if (said) add(value, said, 'text');
  }
  for (const look of buttons.slice(0,2)) if (look.background) add(look.background, 0, 'button');
  const themes = all('meta[name="theme-color" i][content]').map(el => attr(el,'content'));
  for (const theme of themes) add(theme, 0, 'theme-color');
  const declared = Object.entries(styles.variables).filter(([,value]) => hex(value));
  const named = declared.filter(([key]) => /^--([a-z]+-)*(brand|primary|accent)(-(color|500|600|default|base))?$/i.test(key)).map(([,value]) => value);
  for (const value of named) add(value, 0, 'variable');
  const palette = [...counted.values()].sort((a,b) => b.count-a.count || (a.hex<b.hex ? -1 : 1));
  // One that nothing on the page has is a leftover.
  const used = named.filter(value => counted.get(hex(value))?.count);
  const strong = value => value && vivid(value)>0.15;
  const candidates = [buttons[0]?.background, ...used, ...themes, link && hex(link.color), ...palette.filter(one => one.count).map(one => one.hex)];
  const primary = hex(candidates.find(strong)) ?? hex(buttons[0]?.background);
  // What can be read on the background: a first paragraph may be on a picture.
  const readable = value => value && Math.abs(light(value)-light(background))>0.3;
  const words = [typography.p?.color, hex(body.color), ...palette.filter(one => one.sources.includes('text')).map(one => one.hex)].find(readable) ?? hex(body.color);
  const colors = {primary, background, text:words, link:link ? hex(link.color) : null, palette:palette.slice(0,16)};

  // Where a font comes from, by the address of its files.
  const faces = {};
  for (const [base, rule] of styles.faces) {
    const say = name => new RegExp('(?:^|;)\\s*'+name+'\\s*:\\s*("[^"]*"|\'[^\']*\'|[^;]*)','i').exec(rule)?.[1].trim();
    const family = say('font-family')?.replace(/^["']|["']$/g,'');
    // The addresses may hold semicolons, as `data:` ones do.
    const reference = [...rule.matchAll(/url\(\s*("[^"]*"|'[^']*'|[^)]*?)\s*\)/gi)].map(found => found[1].replace(/^["']|["']$/g,''));
    const file = reference.find(one => /woff2/i.test(one)) ?? reference[0];
    if (!family) continue;
    let url = null;
    if (file && !file.startsWith('data:')) try { url = new URL(file, base).href; } catch {}
    (faces[family.toLowerCase()] ??= []).push({url, weight:say('font-weight') ?? '400', style:say('font-style') ?? 'normal'});
  }
  const generic = /^(serif|sans-serif|monospace|cursive|fantasy|math|emoji|system-ui|ui-[\w-]+|-apple-system|blinkmacsystemfont|inherit|initial)$/i;
  const fonts = new Map();
  const uses = [['body',body], ...Object.keys(typography).map(kind => [kind,usual(speaking(kind))]),
    ['button',usual(speaking('button'))], ['link',link]];
  for (const [use, css] of uses) {
    const family = families(css?.['font-family'])[0];
    if (!family || generic.test(family)) continue;
    const key = family.toLowerCase();
    if (!fonts.has(key)) {
      const files = faces[key] ?? [], hosts = files.map(face => face.url && new URL(face.url).hostname).filter(Boolean);
      const source = hosts.includes('fonts.gstatic.com') ? 'google' : hosts.some(host => /typekit\.net$/.test(host)) ? 'adobe'
        : files.length ? 'site' : 'system';
      const seen = new Set();
      fonts.set(key, {family, source, usedFor:[], faces:files.filter(face => {
        const same = JSON.stringify(face);
        return !seen.has(same) && seen.add(same);
      }).slice(0,12)});
    }
    fonts.get(key).usedFor.push(use);
  }

  const size = el => {
    const read = name => { const n=parseFloat(attr(el,name)); return n>0 && !attr(el,name).endsWith('%') ? n : null; };
    const box = attr(el,'viewBox').split(/[\s,]+/).map(Number);
    return {width:read('width') ?? (box[2] || null), height:read('height') ?? (box[3] || null)};
  };
  const drawing = svg => {
    const copy = svg.cloneNode(true);
    // Its shapes may be kept elsewhere on the page.
    const wanted = all('use',copy).map(use => attr(use,'href') || attr(use,'xlink:href')).filter(ref => /^#./.test(ref));
    for (const ref of new Set(wanted)) {
      const kept = document.getElementById(ref.slice(1));
      if (kept && !svg.contains(kept)) copy.insertBefore(kept.cloneNode(true), copy.firstChild);
    }
    // Those a template left behind are not XML.
    for (const el of [copy, ...all('*',copy)]) for (const {name} of Array.from(el.attributes)) if (/^[:@]/.test(name)) el.removeAttribute(name);
    if (!copy.hasAttribute('xmlns')) copy.setAttribute('xmlns','http://www.w3.org/2000/svg');
    // Without anything drawn, or only a reference to another file.
    if (!copy.querySelector('path,polygon,rect,circle,ellipse,image,text,line,polyline')) return null;
    const source = copy.outerHTML;
    return source.length>100000 ? null : source;
  };
  const isHome = a => { try { const to=new URL(attr(a,'href'),document.baseURI); return to.origin===page.origin && /^\/([a-z]{2}([-_][a-z]{2})?\/?)?$/i.test(to.pathname) && !to.hash; } catch { return false; } };
  // The path alone: a site's own name is in the address of all it shows.
  const imagePath = el => { const src=attr(el,'src'); return src.startsWith('data:') ? '' : src.replace(/^(https?:)?\/\/[^/]*/i,''); };
  const says = el => [el.id, attr(el,'class'), attr(el,'alt'), attr(el,'aria-label'), attr(el,'title'), attr(el,'data-testid'), el.localName==='img' ? imagePath(el) : text(el).slice(0,80)].join(' ').toLowerCase();
  const logos = [], seen = new Set();
  const offer = (score, logo) => {
    const key = logo.url ?? logo.svg;
    if (!key || seen.has(key)) return;
    seen.add(key);
    logos.push({score, logo});
  };
  for (const el of all('img,svg')) {
    if (el.parentElement?.closest('svg') || isRemoved(el)) continue;
    let score = 0;
    const own = says(el);
    if (/logo|wordmark|brandmark|lockup/.test(own)) score += 3;
    if (bare(own).includes(bare(name)) || bare(own).includes(bare(label))) score += 2;
    const around = el.closest('a[href]');
    if (around && isHome(around)) score += 5;
    else if (around) score -= 2;
    for (let up=el.parentElement, i=0; up && i<4; up=up.parentElement, i++) {
      const said = [up.id, attr(up,'class'), attr(up,'aria-label')].join(' ').toLowerCase();
      if (/logos|customer|partner|client|sponsor/.test(said)) score -= 5;
      else if (/logo|brand/.test(said)) score += 1;
    }
    if (el.closest('header,nav,[role=banner],[role=navigation]')) score += 3;
    else if (el.closest('footer')) score -= 2;
    else if (el.closest('main,section,article')) score -= 2;
    if (el.closest('button')) score -= 4;
    if (score<5) continue;
    if (el.localName==='svg') offer(score, {type:'svg', svg:drawing(el), ...size(el)});
    else {
      const url = whole(attr(el,'src') || attr(el,'data-src'));
      if (attr(el,'src') || attr(el,'data-src')) offer(score, {type:'image', url, ...size(el), alt:attr(el,'alt') || null});
      for (const source of all('source[srcset][media*="prefers-color-scheme"]', el.parentElement?.localName==='picture' ? el.parentElement : el))
        offer(score-0.5, {type:'image', url:whole(attr(source,'srcset').split(/[\s,]/)[0]), ...size(el), alt:attr(el,'alt') || null, media:attr(source,'media')});
    }
  }
  const stated = [company.logo].flat()[0];
  const said = typeof stated==='string' ? stated : first(stated?.url) ?? first(stated?.contentUrl);
  if (said && whole(said)) offer(6.5, {type:'declared', url:whole(said), width:parseFloat(stated.width) || null, height:parseFloat(stated.height) || null});
  logos.sort((a,b) => b.score-a.score);

  const icons = all('link[rel][href]').filter(el => /(^|\s)(icon|apple-touch-icon(-precomposed)?|mask-icon|fluid-icon)(\s|$)/i.test(attr(el,'rel')))
    .map(el => ({url:whole(attr(el,'href')), rel:attr(el,'rel').toLowerCase(), type:attr(el,'type') || null, sizes:attr(el,'sizes') || null, ...attr(el,'media') && {media:attr(el,'media')}}));
  const images = [...new Set(['og:image','og:image:url','twitter:image','twitter:image:src'].map(one => meta(one)).filter(Boolean).map(whole).filter(Boolean))];

  // Profiles elsewhere. Each takes the path of a profile, and not that of a
  // post, a share button or the service's own pages.
  const single = /^\/@?[\w.\-]+\/?$/;
  const services = {
    x:[/^(x|twitter)\.com$/, single], facebook:[/^(facebook|fb)\.com$/, /^\/((pages|people|groups)\/.+|[\w.\-]+\/?)$/], instagram:[/^instagram\.com$/, single],
    linkedin:[/^([a-z]{2}\.)?linkedin\.com$/, /^\/(company|school|in|showcase)\/[^/]+/], youtube:[/^youtube\.com$/, /^\/(@|c\/|channel\/|user\/)[^/]+|^\/[\w\-]+\/?$/],
    github:[/^github\.com$/, /^\/[\w\-]+\/?$/], gitlab:[/^gitlab\.com$/, single], tiktok:[/^tiktok\.com$/, /^\/@[^/]+\/?$/], threads:[/^threads\.(net|com)$/, /^\/@[^/]+\/?$/],
    bluesky:[/^bsky\.app$/, /^\/profile\/[^/]+\/?$/], mastodon:[/^(mastodon|fosstodon|hachyderm|mstdn)\.[a-z]+$/, /^\/@[^/]+\/?$/], pinterest:[/^([a-z]{2}\.)?pinterest\.[a-z.]+$/, single],
    reddit:[/^reddit\.com$/, /^\/(r|u|user)\/[^/]+\/?$/], discord:[/^(discord\.gg|discord\.com)$/, /^\/(invite\/)?[\w\-]+\/?$/], telegram:[/^(t\.me|telegram\.me)$/, /^\/[\w+\-]+\/?$/],
    whatsapp:[/^(wa\.me|whatsapp\.com)$/, /^\/(\d+|channel\/[^/]+)\/?$/], medium:[/^(medium\.com|[\w\-]+\.medium\.com)$/, /^\/(@?[\w.\-]+\/?)?$/], twitch:[/^twitch\.tv$/, single],
    vimeo:[/^vimeo\.com$/, /^\/[a-z][\w\-]*\/?$/i], dribbble:[/^dribbble\.com$/, single], behance:[/^behance\.net$/, single], spotify:[/^open\.spotify\.com$/, /^\/(show|artist|user)\/[^/]+/],
    snapchat:[/^snapchat\.com$/, /^\/add\/[^/]+/], crunchbase:[/^crunchbase\.com$/, /^\/organization\/[^/]+/], producthunt:[/^producthunt\.com$/, /^\/(products|posts|@)[^/]*\/?[^/]*/],
    yelp:[/^yelp\.[a-z.]+$/, /^\/biz\/[^/]+/], tripadvisor:[/^tripadvisor\.[a-z.]+$/, /_Review-/], slack:[/^[\w\-]+\.slack\.com$/, /^\//],
    appstore:[/^(apps|itunes)\.apple\.com$/, /\/id\d+/], playstore:[/^play\.google\.com$/, /^\/store\/apps\/(details|dev)/],
  };
  const reserved = /^\/(share|sharer|sharer\.php|intent|login|signup|join|home|search|hashtag|explore|features|pricing|about|privacy|terms|watch|policies|legal|help|settings|download|channels|playlist|results|feed|dialog|i|p|tr|share\.php|enterprise|security|marketplace|topics|collections|contact|site|customer-stories)(\/|$)/i;
  const mine = page.hostname.replace(/^www\./,'');
  const found = {};
  const consider = (to, score) => {
    if (!to) return;
    to = new URL(to);
    const host = to.hostname.replace(/^(www|m|web|mobile)\./,'');
    if (!/^https?:$/.test(to.protocol) || host===mine) return;
    for (const [service, [hosts, path]] of Object.entries(services)) {
      if (!hosts.test(host) || !path.test(to.pathname) || reserved.test(to.pathname)) continue;
      const handle = bare(to.pathname.split('/').filter(Boolean).at(-1) || host.split('.')[0]);
      if (handle.length>1 && bare(label)===handle || bare(name)===handle) score += 3;
      else if (handle.includes(bare(label)) || handle.includes(bare(name))) score += 2;
      if (!(found[service]?.score>=score)) {
        to.hash = '';
        if (service!=='playstore') to.search = '';
        found[service] = {score, url:to.href};
      }
      return;
    }
  };
  for (const link of [company.sameAs].flat()) if (typeof link==='string' && whole(link)) consider(whole(link), 10);
  for (const {el, to} of anchors) consider(to, el.closest('footer') ? 2 : el.closest('main,article') ? 0 : 1);
  const socials = Object.fromEntries(Object.entries(found).map(([service,{url}]) => [service,url]));

  const pages = {about:/about([\s-]?us)?|company/, careers:/careers?|jobs/, contact:/contact([\s-]?us)?/, blog:/blog/, pricing:/pricing|plans/, docs:/docs|documentation/,
    privacy:/privacy([\s-]?(policy|notice))?/, terms:/terms([\s-]?(of[\s-](service|use)|and[\s-]conditions|&[\s-]conditions))?|legal/};
  const links = {};
  for (const [key, words] of Object.entries(pages)) {
    const exact = new RegExp(`^(${words.source})$`,'i'), part = new RegExp(`(^|/)(${words.source})(\\.html?)?/?$`,'i');
    let best = 0;
    for (const {to, said} of anchors) {
      if (!to) continue;
      // Elsewhere is somebody else's, unless it is a part of the same site.
      if (!/^https?:$/.test(to.protocol) || !`.${to.hostname}`.includes(`.${label}.`)) continue;
      const score = (exact.test(said) ? 2 : said.toLowerCase().includes(key) ? 0.25 : 0) + (part.test(to.pathname) ? 1 : 0) + (to.pathname.toLowerCase().includes(`/${key}/`) ? 0.5 : 0);
      if (score>best) { best = score; links[key] = to.href; }
    }
  }

  const reached = scheme => {
    for (const a of all(`a[href^="${scheme}:" i]`)) {
      let to = attr(a,'href').slice(scheme.length+1).split('?')[0];
      try { to = decodeURIComponent(to); } catch {}
      if (to.trim()) return to.trim();
    }
    return null;
  };
  const place = [company.address].flat()[0];
  const address = !place ? null : typeof place==='string' ? {text:place} : {street:first(place.streetAddress), city:first(place.addressLocality),
    region:first(place.addressRegion), postalCode:first(place.postalCode), country:first(place.addressCountry) ?? first(place.addressCountry?.name)};
  const staff = company.numberOfEmployees;
  const desk = [company.contactPoint].flat()[0];
  return {
    url:document.URL, domain:page.hostname.replace(/^www\./,''), name, description:meta('description','og:description') ?? first(company.description),
    slogan:first(company.slogan), language:document.documentElement.lang || null,
    logo:logos[0]?.logo ?? null, logos:logos.slice(0,8).map(({logo}) => logo), icons, images, colors, fonts:[...fonts.values()],
    styleguide:{mode:light(background)<0.4 ? 'dark' : 'light', typography,
      button:{primary:buttons[0] ?? null, secondary:buttons[1] ?? null}, link:link ? {...typed(link), underline:link['text-decoration-line']==='underline'} : null},
    socials, links,
    company:{legalName:first(company.legalName), email:first(company.email)?.replace(/^mailto:/i,'') ?? first(desk?.email) ?? reached('mailto'), phone:first(company.telephone) ?? first(desk?.telephone) ?? reached('tel'),
      address, founded:first(company.foundingDate), ticker:first(company.tickerSymbol), employees:first(staff) ?? first(staff?.value)},
  };
}
