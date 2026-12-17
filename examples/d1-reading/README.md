# Reading list D1 example

From the Railwork checkout root, build the host and then run:

```sh
cargo run -p railwork-cli -- build --app examples/d1-reading --target cloudflare --out dist/d1-reading
cd dist/d1-reading
wrangler d1 execute DB --local --file ../../examples/d1-reading/schema.sql
wrangler dev
```

Open `http://127.0.0.1:8787/books/1`. The data are synthetic. The zero UUID is a local placeholder, not a deployment configuration.
