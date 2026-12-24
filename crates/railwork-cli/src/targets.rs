//! Target deployment bundle emitters for Cloudflare, Vercel, Netlify, and AWS Amplify.

use clap::ValueEnum;
use std::fs;
use std::path::Path;

#[derive(Copy, Clone, Debug, PartialEq, Eq, ValueEnum)]
pub enum DeployTarget {
    /// Supported: Cloudflare Workers with D1 and PostgreSQL
    Cloudflare,
    /// Experimental; not validated in live staging
    Vercel,
    /// Experimental; not validated in live staging
    Netlify,
    /// Experimental; not validated in live staging
    Amplify,
}

pub struct D1Config {
    pub binding: String,
    pub database_name: String,
    pub database_id: String,
}

impl D1Config {
    pub fn validate(&self) -> Result<(), String> {
        let mut chars = self.binding.bytes();
        let valid = chars.next().is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
            && self.binding.len() <= 255
            && chars.all(|b| b.is_ascii_alphanumeric() || b == b'_');
        if !valid {
            return Err("invalid D1 binding name".into());
        }
        for value in [&self.database_name, &self.database_id] {
            if value.is_empty() || !value.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)) {
                return Err("invalid D1 database name or ID".into());
            }
        }
        Ok(())
    }
}

pub fn parse_d1_configs(raw: &str) -> Result<Vec<D1Config>, String> {
    let input: Vec<serde_json::Value> = serde_json::from_str(raw)
        .map_err(|_| "config/railwork.d1.json must be an array of D1 binding declarations")?;
    let mut bindings = std::collections::HashSet::new();
    input.into_iter().map(|item| {
        let field = |name: &str| item.get(name).and_then(|v| v.as_str()).map(str::to_owned)
            .ok_or_else(|| format!("D1 declaration missing string {name}"));
        let config = D1Config { binding: field("binding")?, database_name: field("database_name")?, database_id: field("database_id")? };
        config.validate()?;
        if !bindings.insert(config.binding.clone()) { return Err("duplicate D1 binding".into()); }
        Ok(config)
    }).collect()
}

#[cfg(test)]
mod d1_config_tests {
    use super::*;

    #[test]
    fn config_keeps_named_bindings_and_rejects_duplicates_and_invalid_names() {
        let a = r#"{"binding":"DB","database_name":"reading","database_id":"11111111-1111-4111-8111-111111111111"}"#;
        let b = r#"{"binding":"INVENTORY","database_name":"stock","database_id":"22222222-2222-4222-8222-222222222222"}"#;
        let configs = parse_d1_configs(&format!("[{a},{b}]")).unwrap();
        assert_eq!(configs.iter().map(|c| c.binding.as_str()).collect::<Vec<_>>(), ["DB", "INVENTORY"]);
        assert!(parse_d1_configs(&format!("[{a},{a}]")).is_err());
        assert!(parse_d1_configs(&format!("[{}]", b.replace("INVENTORY", "INVALID BINDING"))).is_err());
        assert!(parse_d1_configs("[{}]").is_err());
    }
}

pub fn emit_bundle(
    target: DeployTarget,
    out_dir: &Path,
    wasm_src: &Path,
    host_js_src: Option<&Path>,
    app_name: &str,
    d1: &[D1Config],
) -> Result<(), String> {
    fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
    match target {
        DeployTarget::Cloudflare => emit_cloudflare(out_dir, wasm_src, host_js_src, app_name, d1),
        DeployTarget::Vercel => emit_vercel(out_dir, wasm_src, host_js_src),
        DeployTarget::Netlify => emit_netlify(out_dir, wasm_src, host_js_src),
        DeployTarget::Amplify => emit_amplify(out_dir, wasm_src, host_js_src),
    }
}

fn copy_host_and_wasm(
    wasm_src: &Path,
    wasm_dst: &Path,
    host_js_src: Option<&Path>,
    host_dir: &Path,
) -> Result<(), String> {
    if let Some(p) = wasm_dst.parent() {
        fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    fs::copy(wasm_src, wasm_dst)
        .map_err(|e| format!("copy wasm {} -> {}: {}", wasm_src.display(), wasm_dst.display(), e))?;
    if let Some(hsrc) = host_js_src {
        if hsrc.exists() {
            fs::create_dir_all(host_dir).map_err(|e| e.to_string())?;
            fs::copy(hsrc, host_dir.join("index.js")).map_err(|e| e.to_string())?;
            for name in ["abi.js", "abi_generated.js", "d1.js", "kv.js", "http.js", "background.js", "http-vms.js", "telemetry.js", "telemetry.d.ts", "jspi.d.ts"] {
                let module = hsrc.with_file_name(name);
                if module.exists() {
                    fs::copy(module, host_dir.join(name)).map_err(|e| e.to_string())?;
                }
            }
            let dts = hsrc.with_extension("d.ts");
            if dts.exists() {
                let _ = fs::copy(&dts, host_dir.join("index.d.ts"));
            }
        }
    }
    Ok(())
}

fn emit_cloudflare(
    out_dir: &Path,
    wasm_src: &Path,
    host_js_src: Option<&Path>,
    app_name: &str,
    d1: &[D1Config],
) -> Result<(), String> {
    copy_host_and_wasm(
        wasm_src,
        &out_dir.join("railwork.wasm"),
        host_js_src,
        &out_dir.join("host"),
    )?;

    let worker_js = r#"import { connect } from "cloudflare:sockets";
import { createRailworkHost, workerD1Options, workerKvOptions, workerQueueOptions } from "./host/index.js";
import { createHttpVmLanes, httpVmCount, httpVmRoutes } from "./host/http-vms.js";
import railworkWasm from "./railwork.wasm";

let runtime;
function getRuntime(env) {
  if (!runtime) {
    workerD1Options(env);
    const kvOpts = workerKvOptions(env);
    const queueOpts = workerQueueOptions(env);
    const count = httpVmCount(env?.RAILWORK_HTTP_VMS);
    const routes = httpVmRoutes(env?.RAILWORK_HTTP_VM_ROUTES, count);
    const pool = createHttpVmLanes((primary) => createRailworkHost(railworkWasm, {
      env, ...kvOpts, ...queueOpts,
      tcpConnect: primary ? (hostname, port, tls) =>
        connect({ hostname, port }, { secureTransport: tls ? "on" : "starttls" }) : undefined,
    }), count);
    runtime = { pool, routes, count };
  }
  return runtime;
}

export default {
  async fetch(request, env, ctx) {
    const { pool, routes, count } = getRuntime(env);
    const fn = (host) => host.fetch(request);
    const result = count === 1 || routes.has(request.method + " " + new URL(request.url).pathname)
      ? pool.http(fn, request.signal) : pool.primary(fn, request.signal);
    if (count === 2) ctx.waitUntil(result.then(() => {}, () => {}));
    return result;
  },
  async queue(batch, env, _ctx) {
    await getRuntime(env).pool.background((host) => host.queue(batch));
  },
  async scheduled(controller, env, _ctx) {
    await getRuntime(env).pool.background((host) => host.scheduled(controller));
  },
};
"#;
    fs::write(out_dir.join("worker.js"), worker_js).map_err(|e| e.to_string())?;

    let d1_binding: String = d1.iter().map(|config| format!(
        "\n[[d1_databases]]\nbinding = \"{}\"\ndatabase_name = \"{}\"\ndatabase_id = \"{}\"\n",
        config.binding, config.database_name, config.database_id
    )).collect();
    let wrangler_toml = format!(
        r#"name = "{app_name}"
main = "worker.js"
compatibility_date = "2026-07-01"

[build]
command = ""

[[rules]]
type = "CompiledWasm"
globs = ["**/*.wasm"]
fallthrough = false
{d1_binding}"#
    );
    fs::write(out_dir.join("wrangler.toml"), wrangler_toml).map_err(|e| e.to_string())?;
    Ok(())
}

fn emit_vercel(
    out_dir: &Path,
    wasm_src: &Path,
    host_js_src: Option<&Path>,
) -> Result<(), String> {
    let vercel_out = out_dir.join(".vercel/output");
    let func_dir = vercel_out.join("functions/index.func");
    copy_host_and_wasm(
        wasm_src,
        &func_dir.join("railwork.wasm"),
        host_js_src,
        &func_dir.join("host"),
    )?;

    fs::write(
        vercel_out.join("config.json"),
        r#"{
  "version": 3,
  "routes": [
    { "src": "/(.*)", "dest": "/index" }
  ]
}
"#,
    )
    .map_err(|e| e.to_string())?;

    fs::write(
        func_dir.join(".vc-config.json"),
        r#"{
  "runtime": "edge",
  "entrypoint": "index.js"
}
"#,
    )
    .map_err(|e| e.to_string())?;

    let entry_js = r#"import { createRailworkHost } from "./host/index.js";
import wasmModule from "./railwork.wasm?module";

let hostPromise;
export default async function handler(request) {
  hostPromise ??= createRailworkHost(wasmModule);
  const host = await hostPromise;
  return host.fetch(request);
}
"#;
    fs::write(func_dir.join("index.js"), entry_js).map_err(|e| e.to_string())?;
    Ok(())
}

fn emit_netlify(
    out_dir: &Path,
    wasm_src: &Path,
    host_js_src: Option<&Path>,
) -> Result<(), String> {
    let edge_dir = out_dir.join(".netlify/edge-functions");
    copy_host_and_wasm(
        wasm_src,
        &edge_dir.join("railwork.wasm"),
        host_js_src,
        &edge_dir.join("host"),
    )?;

    fs::write(
        edge_dir.join("manifest.json"),
        r#"{
  "functions": [
    { "function": "railwork", "pattern": "^/.*$" }
  ],
  "version": 1
}
"#,
    )
    .map_err(|e| e.to_string())?;

    let edge_js = r#"import { createRailworkHost } from "./host/index.js";

let hostPromise;
async function getHost() {
  if (!hostPromise) {
    const bytes = await Deno.readFile(new URL("./railwork.wasm", import.meta.url));
    hostPromise = createRailworkHost(bytes);
  }
  return hostPromise;
}

export default async (request) => {
  const host = await getHost();
  return host.fetch(request);
};
"#;
    fs::write(edge_dir.join("railwork.js"), edge_js).map_err(|e| e.to_string())?;

    fs::write(
        out_dir.join("netlify.toml"),
        "[[edge_functions]]\npath = \"/*\"\nfunction = \"railwork\"\n",
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn emit_amplify(
    out_dir: &Path,
    wasm_src: &Path,
    host_js_src: Option<&Path>,
) -> Result<(), String> {
    let compute_dir = out_dir.join(".amplify-hosting/compute/default");
    copy_host_and_wasm(
        wasm_src,
        &compute_dir.join("railwork.wasm"),
        host_js_src,
        &compute_dir.join("host"),
    )?;

    fs::write(
        out_dir.join(".amplify-hosting/deploy-manifest.json"),
        r#"{
  "version": 1,
  "framework": { "name": "railwork", "version": "__RAILWORK_VERSION__" },
  "computeResources": [
    {
      "name": "default",
      "runtime": "nodejs22.x",
      "entrypoint": "index.mjs"
    }
  ],
  "routes": [
    { "path": "/*", "target": { "kind": "Compute", "src": "default" } }
  ]
}
"#.replace("__RAILWORK_VERSION__", env!("CARGO_PKG_VERSION")),
    )
    .map_err(|e| e.to_string())?;

    let lambda_mjs = r#"import { readFileSync } from "node:fs";
import net from "node:net";
import tls from "node:tls";
import { createRailworkHost } from "./host/index.js";

function nodeSocketAdapter(hostname, port, useTls) {
  return new Promise((resolve, reject) => {
    const sock = useTls
      ? tls.connect({ host: hostname, port, servername: hostname })
      : net.connect({ host: hostname, port });
    const makeStreams = (s) => {
      const readable = new ReadableStream({
        start(ctrl) {
          s.on("data", (chunk) => ctrl.enqueue(new Uint8Array(chunk)));
          s.on("end", () => ctrl.close());
          s.on("error", (err) => ctrl.error(err));
        },
      });
      const writable = new WritableStream({
        write(chunk) {
          return new Promise((res, rej) => s.write(chunk, (e) => (e ? rej(e) : res())));
        },
        close() {
          s.end();
        },
      });
      return { readable, writable, close: () => s.destroy() };
    };
    sock.once("connect", () => {
      const adapter = makeStreams(sock);
      adapter.startTls = () => makeStreams(tls.connect({ socket: sock, servername: hostname }));
      resolve(adapter);
    });
    sock.once("error", reject);
  });
}

let hostPromise;
export async function handler(event) {
  hostPromise ??= createRailworkHost(
    readFileSync(new URL("./railwork.wasm", import.meta.url)),
    { tcpConnect: nodeSocketAdapter },
  );
  const host = await hostPromise;
  const path = event.rawPath || "/";
  const qs = event.rawQueryString ? `?${event.rawQueryString}` : "";
  const method = event.requestContext?.http?.method || "GET";
  const body = event.isBase64Encoded && event.body
    ? Buffer.from(event.body, "base64")
    : event.body;
  const req = new Request(`https://railwork.amplify${path}${qs}`, {
    method,
    headers: event.headers || {},
    body: method === "GET" || method === "HEAD" ? undefined : body,
  });
  const resp = await host.fetch(req);
  return {
    statusCode: resp.status,
    headers: Object.fromEntries(resp.headers.entries()),
    body: await resp.text(),
  };
}
"#;
    fs::write(compute_dir.join("index.mjs"), lambda_mjs).map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn tmp_dir(tag: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("railwork-cli-test-{}-{}", tag, nanos))
    }

    #[test]
    fn emits_all_four_target_bundles() {
        let root = tmp_dir("bundles");
        fs::create_dir_all(&root).unwrap();
        let fake_wasm = root.join("in.wasm");
        let fake_host = root.join("host.js");
        fs::write(&fake_wasm, b"\0asm\x01\0\0\0").unwrap();
        fs::write(&fake_host, b"export function createRailworkHost(){}").unwrap();
        fs::write(root.join("http-vms.js"), b"export function createHttpVmLanes(){}").unwrap();
        fs::write(root.join("d1.js"), b"export function executeD1(){}").unwrap();
        fs::write(root.join("kv.js"), b"export function createKvBridge(){}").unwrap();

        let cf = root.join("cf");
        emit_bundle(DeployTarget::Cloudflare, &cf, &fake_wasm, Some(&fake_host), "demo", &[]).unwrap();
        let worker = fs::read_to_string(cf.join("worker.js")).unwrap();
        assert!(worker.contains("httpVmCount(env?.RAILWORK_HTTP_VMS)"));
        assert!(worker.contains("workerD1Options(env)"));
        assert!(worker.contains("workerKvOptions(env)"));
        assert!(worker.contains("workerQueueOptions(env)"));
        assert!(!worker.contains("kv: env?.RAILWORK_KV"));
        assert!(worker.contains("pool.http(fn, request.signal)"));
        assert!(worker.contains("pool.primary(fn, request.signal)"));
        assert!(worker.contains("httpVmRoutes(env?.RAILWORK_HTTP_VM_ROUTES, count)"));
        assert!(worker.contains(".background((host) => host.queue"));
        assert!(worker.contains(".background((host) => host.scheduled"));
        assert!(cf.join("host/http-vms.js").exists());
        assert!(cf.join("host/d1.js").exists());
        assert!(cf.join("host/kv.js").exists());
        assert!(cf.join("wrangler.toml").exists());
        assert!(cf.join("railwork.wasm").exists());

        let vc = root.join("vc");
        emit_bundle(DeployTarget::Vercel, &vc, &fake_wasm, Some(&fake_host), "demo", &[]).unwrap();
        assert!(vc.join(".vercel/output/config.json").exists());
        assert!(vc.join(".vercel/output/functions/index.func/.vc-config.json").exists());
        assert!(vc.join(".vercel/output/functions/index.func/index.js").exists());

        let nl = root.join("nl");
        emit_bundle(DeployTarget::Netlify, &nl, &fake_wasm, Some(&fake_host), "demo", &[]).unwrap();
        assert!(nl.join(".netlify/edge-functions/railwork.js").exists());
        assert!(nl.join(".netlify/edge-functions/manifest.json").exists());
        assert!(nl.join("netlify.toml").exists());

        let amp = root.join("amp");
        emit_bundle(DeployTarget::Amplify, &amp, &fake_wasm, Some(&fake_host), "demo", &[]).unwrap();
        assert!(amp.join(".amplify-hosting/deploy-manifest.json").exists());
        assert!(amp.join(".amplify-hosting/compute/default/index.mjs").exists());

        let _ = fs::remove_dir_all(&root);
    }
}
