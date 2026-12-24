/**
 * Railwork build pipeline.
 *
 * Steps:
 *   1. Prune the CRuby stdlib to `.rb` sources only (no `.so`, no tests,
 *      no docs) so the final `.wasm` stays under the 64 MiB ceiling.
 *   2. Pack a staging VFS tree: `<staging>/app`, `<staging>/stdlib`,
 *      `<staging>/gems`. `crates/railwork-core/build.rs` mounts this tree
 *      at `/` in linear memory.
 *   3. `cargo build --target wasm32-wasip1 --release -p railwork-core`
 *      with `RAILWORK_VFS_DIR=<staging>`.
 *   4. Freeze the warmed interpreter with `wizer`
 *      (`wizer.initialize` -> `rb_gc_compact()` snapshot).
 *   5. Emit `dist/railwork.wasm`, the compiled WinterCG host, and a
 *      ready-to-serve `dist/worker.mjs` for workerd/Cloudflare.
 *
 * Usage:
 *   railwork build [--app <dir>] [--stdlib <dir>] [--out <dir>]
 *                  [--wizer <path>] [--target wasm32-wasip1]
 *                  [--skip-cargo] [--skip-wizer] [--debug]
 */

import { execFileSync, spawnSync } from "node:child_process";
import {
  cpSync,
  readFileSync,
  existsSync,
  mkdirSync,
  readdirSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

interface Options {
  appDir: string;
  outDir: string;
  stdlibDir: string | null;
  wizerBin: string;
  target: string;
  release: boolean;
  skipCargo: boolean;
  skipWizer: boolean;
  hostStubs: boolean;
}

const EXCLUDED_DIR_NAMES = new Set([
  "node_modules",
  ".github",
  "test",
  "spec",
  ".vfs-staging",
  ".wrangler",
  ".git",
  "tmp",
  "log",
  "dist",
  "target",
  ".bundle",
  "coverage",
  "__pycache__",
]);

const PRUNED_STDLIB_SEGMENTS = new Set([
  "test",
  "spec",
  "tests",
  "sample",
  "samples",
  "doc",
  "docs",
  "benchmark",
  "benchmarks",
  "ri",
]);

function printHelp(): void {
  console.log(
    [
      "railwork build — prune stdlib, pack VFS, cargo build, wizer snapshot",
      "",
      "  --app <dir>       application directory containing config.ru",
      "                    (default: ./examples/v8-hello-rack, else cwd)",
      "  --out <dir>       output directory (default: ./dist)",
      "  --stdlib <dir>    CRuby stdlib dir to prune (default: $RAILWORK_STDLIB_DIR,",
      "                    ruby.wasm tree next to $RAILWORK_LIBRUBY_DIR, or host ruby)",
      "  --wizer <path>    path to the wizer binary (default: $WIZER_BIN or PATH)",
      "  --target <triple> rust target (default: wasm32-wasip1)",
      "  --debug           build the core crate without --release",
      "  --skip-cargo      reuse an existing target/<target>/<profile> artifact",
      "  --skip-wizer      copy the raw artifact without snapshotting",
      "  Supported target: Cloudflare Workers (D1/PostgreSQL)",
      "  --host-stubs      build with Rust-defined env.host_* stubs (required",
      "                    for wizer, which cannot provide custom JS imports)",
      "  --help            show this help",
    ].join("\n"),
  );
}

function parseArgs(argv: string[]): Options {
  const repoRoot = findRepoRoot(resolve("."));
  let appDir = "";
  let outDir = resolve("dist");
  let stdlibDir: string | null = process.env.RAILWORK_STDLIB_DIR ?? null;
  let wizerBin = process.env.WIZER_BIN ?? "wizer";
  let target = "wasm32-wasip1";
  let release = true;
  let skipCargo = false;
  let skipWizer = false;
  let hostStubs = false;

  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    const next = (): string => {
      const value = argv[++i];
      if (value === undefined) {
        throw new Error(`missing value for ${arg}`);
      }
      return value;
    };
    switch (arg) {
      case "--app":
        appDir = resolve(next());
        break;
      case "--out":
        outDir = resolve(next());
        break;
      case "--stdlib":
        stdlibDir = resolve(next());
        break;
      case "--wizer":
        wizerBin = next();
        break;
      case "--target":
        target = next();
        break;
      case "--debug":
        release = false;
        break;
      case "--skip-cargo":
        skipCargo = true;
        break;
      case "--skip-wizer":
        skipWizer = true;
        break;
      case "--host-stubs":
        hostStubs = true;
        break;
      case "--help":
      case "-h":
        printHelp();
        process.exit(0);
        break;
      default:
        throw new Error(`unknown argument: ${arg} (see --help)`);
    }
  }

  if (!appDir) {
    const example = join(repoRoot, "examples", "v8-hello-rack");
    if (existsSync(join(resolve("."), "config.ru"))) {
      appDir = resolve(".");
    } else if (existsSync(join(example, "config.ru"))) {
      appDir = example;
    } else {
      throw new Error(
        "no application found: pass --app <dir> containing config.ru",
      );
    }
  }

  return {
    appDir,
    outDir,
    stdlibDir,
    wizerBin,
    target,
    release,
    skipCargo,
    skipWizer,
    hostStubs,
  };
}

/** Walk up from `start` until a directory containing the workspace
 *  `crates/railwork-core/Cargo.toml` is found. */
function findRepoRoot(start: string): string {
  let dir = start;
  for (;;) {
    if (existsSync(join(dir, "crates", "railwork-core", "Cargo.toml"))) {
      return dir;
    }
    const parent = dirname(dir);
    if (parent === dir) {
      // Fall back to the monorepo layout relative to this file:
      // packages/cli/src/build.ts -> repo root is ../../..
      const here = dirname(fileURLToPath(import.meta.url));
      return resolve(here, "..", "..", "..");
    }
    dir = parent;
  }
}

function copyTree(
  src: string,
  dest: string,
  shouldCopy: (relativePath: string, isDirectory: boolean) => boolean,
): number {
  let copied = 0;
  const walk = (current: string): void => {
    const entries = readdirSync(current, { withFileTypes: true }).sort((a, b) =>
      a.name.localeCompare(b.name),
    );
    for (const entry of entries) {
      const srcPath = join(current, entry.name);
      const relPath = relative(src, srcPath).split("\\").join("/");
      const destPath = join(dest, relPath);
      if (entry.isDirectory()) {
        if (EXCLUDED_DIR_NAMES.has(entry.name)) {
          continue;
        }
        if (!shouldCopy(relPath, true)) {
          continue;
        }
        mkdirSync(destPath, { recursive: true });
        walk(srcPath);
        continue;
      }
      if (!entry.isFile() || !shouldCopy(relPath, false)) {
        continue;
      }
      mkdirSync(dirname(destPath), { recursive: true });
      cpSync(srcPath, destPath, { recursive: false });
      copied += 1;
    }
  };
  if (existsSync(src)) {
    walk(src);
  }
  return copied;
}

function packApp(relativePath: string, isDirectory: boolean): boolean {
  if (isDirectory) return true;
  const path = relativePath.toLowerCase(), name = path.split("/").at(-1)!;
  if (path === "config/master.key" || (path.startsWith("config/credentials/") && name.endsWith(".key")) ||
      (name.startsWith(".env.") && name !== ".env.example")) return false;
  if (name === ".env" || name.endsWith(".key"))
    throw new Error("refusing to embed sensitive file " + relativePath + "; use runtime environment bindings");
  return true;
}

/**
 * Prune a CRuby stdlib tree to pure-Ruby sources.
 *
 * Accepts either `<prefix>/lib/ruby` (containing a version directory such
 * as `3.3.0/`) or the version directory itself. Only `.rb` files are kept:
 * native extensions cannot be `dlopen`ed inside a single-threaded
 * `wasm32-wasip1` isolate, so shipping `.so` files would only bloat the
 * snapshot. Test/spec/doc trees are dropped entirely.
 */
function pruneStdlib(srcDir: string, destDir: string): number {
  if (!existsSync(srcDir)) {
    return 0;
  }
  mkdirSync(destDir, { recursive: true });
  return copyTree(srcDir, destDir, (relPath, isDirectory) => {
    const segments = relPath.split("/");
    if (segments.some((seg) => PRUNED_STDLIB_SEGMENTS.has(seg))) {
      return false;
    }
    return isDirectory || relPath.endsWith(".rb");
  });
}

/** Best-effort discovery of a CRuby stdlib directory to prune. */
function discoverStdlibDir(explicit: string | null): string | null {
  if (explicit && existsSync(explicit)) {
    return explicit;
  }
  const rubyLibDir = process.env.RAILWORK_LIBRUBY_DIR;
  if (rubyLibDir) {
    const sibling = join(rubyLibDir, "..", "ruby");
    if (existsSync(sibling)) {
      return sibling;
    }
  }
  // Host ruby (development convenience; arch-specific .so files are pruned,
  // pure-Ruby stdlib files are portable to the Wasm build).
  try {
    const out = execFileSync(
      "ruby",
      ["-e", "print RbConfig::CONFIG['rubylibdir']"],
      { encoding: "utf8" },
    ).trim();
    if (out && existsSync(out)) {
      return out;
    }
  } catch {
    // ruby not on PATH — the caller proceeds without a packed stdlib.
  }
  return null;
}

function runCargoBuild(opts: Options, repoRoot: string, stagingDir: string): void {
  const args = [
    "build",
    "--target",
    opts.target,
    "-p",
    "railwork-core",
  ];
  if (opts.release) {
    args.push("--release");
  }
  if (opts.hostStubs) {
    args.push("--features", "host-stubs");
  }
  console.log(`$ cargo ${args.join(" ")}`);
  const result = spawnSync("cargo", args, {
    cwd: repoRoot,
    stdio: "inherit",
    env: {
      ...process.env,
      RAILWORK_VFS_DIR: stagingDir,
    },
    shell: process.platform === "win32",
  });
  if (result.error) {
    throw new Error(`failed to spawn cargo: ${result.error.message}`);
  }
  if (result.status !== 0) {
    throw new Error(`cargo build failed with exit code ${result.status}`);
  }
}

function runWizer(wizerBin: string, input: string, output: string): void {
  console.log(`$ ${wizerBin} ${input} -o ${output} --allow-wasi`);
  const result = spawnSync(
    wizerBin,
    [input, "-o", output, "--allow-wasi"],
    { stdio: "inherit", shell: process.platform === "win32" },
  );
  if (result.error) {
    throw new Error(
      `failed to run wizer (${result.error.message}). Install it with ` +
        `\`cargo install wizer --locked\` or download a bytecodealliance/wizer ` +
        `release binary, then pass --wizer <path> or set WIZER_BIN.`,
    );
  }
  if (result.status !== 0) {
    throw new Error(`wizer failed with exit code ${result.status}`);
  }
}

function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KiB`;
  return `${(n / (1024 * 1024)).toFixed(2)} MiB`;
}

function writeWorkerEntry(outDir: string): void {
  const workerSource = `import { connect } from "cloudflare:sockets";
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
`;
  writeFileSync(join(outDir, "worker.mjs"), workerSource, "utf8");
}

function main(): void {
  const opts = parseArgs(process.argv.slice(2));
  const repoRoot = findRepoRoot(opts.appDir);
  const stagingDir = join(opts.outDir, ".vfs-staging");
  const profile = opts.release ? "release" : "debug";

  console.log("railwork: staging VFS");
  rmSync(stagingDir, { recursive: true, force: true });
  mkdirSync(stagingDir, { recursive: true });

  // 1. Application -> /app
  const appDest = join(stagingDir, "app");
  const appFiles = copyTree(opts.appDir, appDest, packApp);
  console.log(
    `  app:    ${appFiles} entries from ${opts.appDir} -> /app`,
  );

  // 2. Pruned stdlib -> /stdlib
  const stdlibDir = discoverStdlibDir(opts.stdlibDir);
  if (stdlibDir) {
    const stdlibFiles = pruneStdlib(stdlibDir, join(stagingDir, "stdlib"));
    console.log(
      `  stdlib: ${stdlibFiles} .rb files pruned from ${stdlibDir} -> /stdlib`,
    );
  } else {
    console.log(
      "  stdlib: none found (set --stdlib or RAILWORK_STDLIB_DIR); " +
        "only the app and gem bridge will be packed",
    );
  }

  // 3. Gem bridge -> /gems/railwork/lib (build.rs also packs this tree;
  //    staging it here keeps the VFS self-describing for debugging).
  const gemLibSrc = join(repoRoot, "gems", "railwork", "lib");
  const gemFiles = copyTree(
    gemLibSrc,
    join(stagingDir, "gems", "railwork", "lib"),
    () => true,
  );
  console.log(`  gem:    ${gemFiles} entries -> /gems/railwork/lib`);

  const lockFile = join(opts.appDir, "Gemfile.lock");
  const lock = existsSync(lockFile) ? readFileSync(lockFile, "utf8") : "";
  const specs = new Set<string>();
  let inSpecs = false;
  for (const line of lock.split(/\r?\n/)) {
    if (line && !line.startsWith(" ")) inSpecs = false;
    if (line === "  specs:") inSpecs = true;
    const name = inSpecs ? /^    ([\w-]+) \(/.exec(line)?.[1] : undefined;
    if (name) specs.add(name);
  }
  for (const adapter of ["railwork-d1", "railwork-pg", "railwork-mongo", "railwork-firebase"]) {
    if (!specs.has(adapter)) continue;
    const dir = join(repoRoot, "gems", adapter, "lib");
    if (!existsSync(dir)) throw new Error("missing local adapter gem " + adapter);
    copyTree(dir, join(stagingDir, "gems", adapter, "lib"), () => true);
  }

  // 4. Compile the core crate.
  if (!opts.skipCargo) {
    runCargoBuild(opts, repoRoot, stagingDir);
  }
  const rawWasm = join(
    repoRoot,
    "target",
    opts.target,
    profile,
    "railwork_core.wasm",
  );
  if (!existsSync(rawWasm)) {
    throw new Error(
      `cargo artifact not found at ${rawWasm}; run without --skip-cargo first`,
    );
  }

  // 5. Snapshot with Wizer and assemble the output directory.
  mkdirSync(opts.outDir, { recursive: true });
  const finalWasm = join(opts.outDir, "railwork.wasm");
  if (opts.skipWizer) {
    cpSync(rawWasm, finalWasm, { recursive: false });
    console.log(`railwork: copied raw artifact -> ${finalWasm} (wizer skipped)`);
  } else {
    runWizer(opts.wizerBin, rawWasm, finalWasm);
    console.log(`railwork: wizer snapshot -> ${finalWasm}`);
  }

  const hostDist = join(repoRoot, "packages", "host-wintercg", "dist", "index.js");
  if (existsSync(hostDist)) {
    const hostDest = join(opts.outDir, "host");
    mkdirSync(hostDest, { recursive: true });
    cpSync(hostDist, join(hostDest, "index.js"), { recursive: false });
    for (const name of ["abi.js", "abi_generated.js", "d1.js", "kv.js", "background.js", "http.js", "http-vms.js", "telemetry.js", "jspi.d.ts"]) {
      const source = hostDist.replace(/index\.js$/, name);
      if (existsSync(source)) cpSync(source, join(hostDest, name));
    }
    const hostTypes = hostDist.replace(/index\.js$/, "index.d.ts");
    if (existsSync(hostTypes)) {
      cpSync(hostTypes, join(hostDest, "index.d.ts"), { recursive: false });
    }
    console.log("railwork: copied WinterCG host -> dist/host/");
  } else {
    console.log(
      "railwork: warning: packages/host-wintercg/dist/index.js not built; " +
        "run `pnpm --filter @railwork/host-wintercg run build` first",
    );
  }
  writeWorkerEntry(opts.outDir);

  const size = statSync(finalWasm).size;
  const rawSize = statSync(rawWasm).size;
  console.log("");
  console.log(`  raw artifact : ${formatBytes(rawSize)} (${rawWasm})`);
  console.log(`  final wasm   : ${formatBytes(size)} (${finalWasm})`);
  console.log(`  worker entry : ${join(opts.outDir, "worker.mjs")}`);
  if (size > 64 * 1024 * 1024) {
    console.log(
      "  WARNING: final wasm exceeds the 64 MiB hard limit; prune the " +
        "stdlib further or strip the app tree",
    );
  }
  // Sanity: the staging tree must contain the app entry point.
  const stagedConfigRu = join(stagingDir, "app", "config.ru");
  if (!existsSync(stagedConfigRu)) {
    console.log(
      `  WARNING: ${stagedConfigRu} missing from the VFS; check --app`,
    );
  }
}

try {
  main();
} catch (error) {
  console.error(`railwork: ${error instanceof Error ? error.message : String(error)}`);
  process.exit(1);
}
