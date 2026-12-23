type Product = { slug: string, name: string, price: number };
type Catalog = { prefix: string, currency: string, products: Product[] };

const http: typeof import('node:http') = require('node:http');
const util: typeof import('node:util') = require('node:util');
const catalog: Catalog = require('./config.json');

let requests = 0;
const server = http.createServer((request, response) => {
  const path = (request.url ?? '').split('?')[0];
  const item = catalog.products.find(p => catalog.prefix + p.slug === path);
  response.statusCode = item ? 200 : 404;
  response.setHeader('Content-Type', 'application/json; charset=utf-8');
  response.setHeader('X-Currency', catalog.currency);
  const payload = item
    ? { name: item.name, display: util.format('%s %d', catalog.currency, item.price) }
    : { error: 'missing' };
  response.end(JSON.stringify(payload));
  if (++requests === 3) server.close();
});

server.listen(0, '127.0.0.1', () => {
  const addr = server.address();
  if (!addr || typeof addr === 'string') throw Error('missing address');
  console.error('READY', addr.port);
});
