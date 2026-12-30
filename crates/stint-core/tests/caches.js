// What the Cache API does, one line to `say` for each thing. The test runs it
// in Stint; the lines it expects are what Chrome says to the same script, but
// for `Vary`: Chrome keeps one answer for a URL, and the standard one for each
// value of the headers it names.
const name = promise => promise.then(value => 'gave ' + value, error => error.name);
const body = async response => response === undefined ? 'nothing' : response.status + ' ' + await response.text();
const paths = requests => requests.map(r => r.url.slice(location.origin.length)).join(' ');
for (const old of await caches.keys()) await caches.delete(old);

say(caches instanceof CacheStorage, String(caches), await name(Promise.resolve().then(() => new Cache())));
const one = await caches.open('one');
say(one instanceof Cache, await caches.has('one'), await caches.has('two'));
await one.put('/a?x=1#part', new Response('first', {status: 201, statusText: 'Made', headers: {'X-One': '1'}}));
const got = await one.match('/a?x=1');
say(got.status, got.statusText, got.headers.get('x-one'), got.type, await got.text());
say(await body(await one.match('/a?x=1#other')), '|', await body(await one.match('/a')), '|',
  await body(await one.match('/a?y', {ignoreSearch: true})));

// A second answer takes the place of the first, and goes to the end.
await one.put('/b', new Response('b'));
await one.put(new URL('/a?x=1', location.href), new Response('second'));
say(paths(await one.keys()), '|', await body(await one.match('/a?x=1')), '|', (await one.matchAll()).length);

// Only GET is kept, and other methods find nothing unless told to.
say(await name(one.put(new Request('/b', {method: 'POST'}), new Response(''))),
  await body(await one.match(new Request('/b', {method: 'POST'}))),
  await body(await one.match(new Request('/b', {method: 'HEAD'}), {ignoreMethod: true})));

// `Vary` keeps an answer for each value of the header.
const speaks = language => new Request('/v', {headers: {'x-language': language}});
const varied = text => new Response(text, {headers: {vary: 'Accept-Encoding, X-Language'}});
await one.put(speaks('en'), varied('hello'));
await one.put(speaks('fr'), varied('bonjour'));
say(await body(await one.match(speaks('fr'))), await body(await one.match('/v')),
  await body(await one.match('/v', {ignoreVary: true})), (await one.matchAll('/v', {ignoreVary: true})).length,
  (await one.keys('/v', {ignoreVary: true})).map(r => r.headers.get('x-language')));

// What may not be kept.
const used = new Response('x');
await used.text();
say(await name(one.put('/n', used)), await name(one.put('/n', new Response('', {headers: {vary: '*'}}))),
  await name(one.put('/n', new Response('', {status: 206}))), await name(one.put('ftp://a.test/', new Response(''))),
  await name(one.put('/n', 'text')), await name(one.put('/n', new Response(null, {status: 204}))));
const taken = new Response('taken');
await one.put('/t', taken);
say(taken.bodyUsed, (await one.match('/n')).body, await one.delete('/n'), await one.delete('/n'));

// Bytes come back as they were, each time in a body of their own.
await one.put('/bytes', new Response(new Uint8Array([0, 255, 10, 13])));
(await one.match('/bytes')).arrayBuffer().then(bytes => new Uint8Array(bytes).fill(1));
say([...new Uint8Array(await (await one.match('/bytes')).arrayBuffer())]);

// The caches are searched in the order they were made.
const two = await caches.open('two');
await two.put('/b', new Response('from two'));
await two.put('/only', new Response('two'));
say(await caches.keys(), await body(await caches.match('/b')), await body(await caches.match('/only')),
  await body(await caches.match('/b', {cacheName: 'two'})), await body(await caches.match('/b', {cacheName: 'none'})));

// One that is open outlasts its name.
say(await caches.delete('one'), await caches.delete('one'), await body(await one.match('/b')),
  await body(await caches.match('/a?x=1')), (await (await caches.open('one')).keys()).length);
