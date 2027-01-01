# links

A link shortener written in Ray: an HTTP server, SQLite and a small CLI.

```bash
LINKS_TOKEN=secret rayline run -- serve
```

```bash
curl -H 'authorization: Bearer secret' -d '{"url":"https://example.com","slug":"home"}' http://127.0.0.1:8080/links
```

`GET /home` redirects and counts the visit, `GET /links` lists, and
`DELETE /home` removes. `add <slug> <url>` and `list` work on the database
directly. `LINKS_DATABASE` and `PORT` change the defaults.
