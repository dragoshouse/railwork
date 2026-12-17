# Stock catalog D1 example

From the Railwork checkout root, build the host and then run:

```sh
cargo run -p railwork-cli -- build --app examples/d1-stock --target cloudflare --out dist/d1-stock
cd dist/d1-stock
wrangler d1 execute INVENTORY --local --file ../../examples/d1-stock/schema.sql
wrangler dev
```

Open `http://127.0.0.1:8787/counts`. The data are synthetic. The zero UUID is a local placeholder, not a deployment configuration.
