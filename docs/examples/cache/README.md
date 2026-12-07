# Response cache

Two-tier response caching (in-memory RAM cache plus NGINX-style persistent disk cache) with path-keyed rules, conditional origin `304` revalidation, and aligned range-slice caching on `www`, while `api` bypasses caching. See [Response cache](../../traffic.md#response-cache).
