# URL Shortener

A Rust URL shortener backed by PostgreSQL, with an in-memory cache and no Redis.

## Features

- Create short URLs with generated or custom aliases
- Optional expiration time
- Cache-aside redirects
- Delete URLs with a secret token

## Architecture

```text
Client -> Rust service -> in-memory cache -> PostgreSQL
```

PostgreSQL is the source of truth. The local cache only speeds up redirects.

## Run locally

```bash
cp .env.example .env
# edit .env and replace the local password
docker compose up -d postgres
cargo run
```

Database migrations run automatically when the service starts.

## API examples

Create a short URL:

```bash
curl -i http://127.0.0.1:3000/urls \
-H 'Content-Type: application/json' \
-d '{"url":"https://example.com","alias":"example"}'
```

Redirect:

```bash
curl -i http://127.0.0.1:3000/example
```

Delete a short URL:

```bash
curl -i -X DELETE http://127.0.0.1:3000/urls/example \
-H "Authorization: Bearer $DELETE_TOKEN"
```

## Cache behavior

- Strategy: cache-aside
- Capacity: 10,000 entries
- TTL: configured with `CACHE_TTL`
- Expired URLs are never served from the cache
- Deleting a URL also removes its cache entry

## Limitations

- The cache is local to one process; this design targets a single instance.
- There is no login, click analytics, or rate limiting.