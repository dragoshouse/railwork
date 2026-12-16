# frozen_string_literal: true

# Minimal Rack 3 application for Railwork.
#
# Packed into the VFS at /app by @railwork/cli and evaluated by
# Railwork::RackBridge.load_config_ru at snapshot time. Run locally with
# `rackup` when the rack gem is available, or serve the built snapshot via
# benchmark.mjs / wrangler.

app = lambda do |env|
  method = env["REQUEST_METHOD"]
  path = env["PATH_INFO"]

  case [method, path]
  when ["GET", "/"]
    body = "Hello from Railwork (statically linked CRuby on wasm32-wasip1)\n"
    [200, { "content-type" => "text/plain; charset=utf-8", "content-length" => body.bytesize.to_s }, [body]]
  when ["GET", "/healthz"]
    [200, { "content-type" => "text/plain" }, ["ok\n"]]
  when ["POST", "/echo"]
    input = env["rack.input"]
    data = input ? input.read.to_s : ""
    headers = {
      "content-type" => (env["CONTENT_TYPE"] || "application/octet-stream"),
      "x-railwork-echo-length" => data.bytesize.to_s,
    }
    [200, headers, [data]]
  else
    body = "Not Found: #{method} #{path}\n"
    [404, { "content-type" => "text/plain; charset=utf-8", "content-length" => body.bytesize.to_s }, [body]]
  end
end

run app
