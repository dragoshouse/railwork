//! `railwork` CLI: `railwork new`, `railwork build`, `railwork dev`.

mod doctor;
mod toolchain;
mod pipeline;
mod prune;
mod scaffold;
mod targets;

use clap::{Parser, Subcommand};
use std::fs;
use std::path::PathBuf;
use targets::{D1Config, DeployTarget};

#[derive(Parser)]
#[command(name = "railwork", version, about = "Railwork Wasm runtime CLI for Rails on V8 isolates")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Scaffold a new Railwork application
    New {
        /// Directory name for the new application
        name: PathBuf,
        #[arg(long, value_enum, default_value = "d1")]
        db: scaffold::Database,
        #[arg(long, value_enum)]
        frontend: Option<scaffold::Frontend>,
    },
    /// Prune stdlib/gems, compile railwork-core, run wasm-opt --asyncify + wizer, emit deploy bundle
    Build {
        /// Application directory containing config.ru
        #[arg(long, default_value = ".")]
        app: PathBuf,
        /// Supported: Cloudflare Workers (D1/PostgreSQL). Other emitters are experimental.
        #[arg(long, value_enum, default_value = "cloudflare")]
        target: DeployTarget,
        /// Database adapter override (pass `d1` to emit a D1 binding)
        #[arg(long)]
        db: Option<String>,
        /// Output directory
        #[arg(long, default_value = "dist")]
        out: PathBuf,
        /// CRuby stdlib directory to prune
        #[arg(long)]
        stdlib: Option<PathBuf>,
        /// Directory of unpacked Ruby gems (lib/ trees) to bundle
        #[arg(long)]
        gems: Option<PathBuf>,
        /// Path to Binaryen wasm-opt binary
        #[arg(long)]
        wasm_opt: Option<PathBuf>,
        /// Path to Wizer binary
        #[arg(long)]
        wizer: Option<PathBuf>,
        /// Build railwork-core with --features host-stubs
        #[arg(long)]
        host_stubs: bool,
        /// Build railwork-core in debug profile
        #[arg(long)]
        debug: bool,
        /// Reuse existing cargo wasm32-wasip1 output
        #[arg(long)]
        skip_cargo: bool,
        /// Skip wizer snapshot (still runs wasm-opt --asyncify unless skipped)
        #[arg(long)]
        skip_wizer: bool,
    },
    /// Audit an app for dependencies, input secrets, and artifact size
    Doctor {
        #[arg(long, default_value = ".")]
        app: PathBuf,
        #[arg(long)]
        wasm: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Build and serve locally via wrangler dev
    Dev {
        /// Application directory containing config.ru
        #[arg(long, default_value = ".")]
        app: PathBuf,
        /// Local port
        #[arg(long, default_value_t = 8787)]
        port: u16,
        /// Output directory
        #[arg(long, default_value = "dist")]
        out: PathBuf,
    },
}

fn main() {
    if let Err(err) = run() {
        eprintln!("railwork: error: {}", err);
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let cli = Cli::parse();
    match cli.command {
        Commands::New { name, db, frontend } => {
            scaffold::create_new_app(&name, db, frontend)?;
            println!("railwork: created {}", name.display());
            Ok(())
        }
        Commands::Build {
            app,
            target,
            db,
            out,
            stdlib,
            gems,
            wasm_opt,
            wizer,
            host_stubs,
            debug,
            skip_cargo,
            skip_wizer,
        } => build_app(
            &app,
            target,
            db.as_deref(),
            &out,
            stdlib.as_deref(),
            gems.as_deref(),
            wasm_opt.as_deref(),
            wizer.as_deref(),
            host_stubs,
            debug,
            skip_cargo,
            skip_wizer,
        ),
        Commands::Doctor { app, wasm, json } => doctor::run(&app, wasm, json),
        Commands::Dev { app, port, out } => {
            build_app(
                &app,
                DeployTarget::Cloudflare,
                None,
                &out,
                None,
                None,
                None,
                None,
                false,
                false,
                false,
                false,
            )?;
            scaffold::run_dev_server(&out, port)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn build_app(
    app: &std::path::Path,
    target: DeployTarget,
    db: Option<&str>,
    out: &std::path::Path,
    stdlib: Option<&std::path::Path>,
    gems: Option<&std::path::Path>,
    wasm_opt_arg: Option<&std::path::Path>,
    wizer_arg: Option<&std::path::Path>,
    host_stubs: bool,
    debug: bool,
    skip_cargo: bool,
    skip_wizer: bool,
) -> Result<(), String> {
    if target != DeployTarget::Cloudflare {
        eprintln!("railwork: warning: {target:?} is experimental; only Cloudflare Workers (D1/PostgreSQL) is supported");
    }
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let app_dir = if app.is_absolute() { app.to_path_buf() } else { cwd.join(app) };
    let out_dir = if out.is_absolute() { out.to_path_buf() } else { cwd.join(out) };
    let repo_root = pipeline::find_repo_root(&cwd);

    let libruby_dir = Some(toolchain::libruby_dir()?);
    let stdlib_dir = pipeline::discover_stdlib_dir(stdlib, libruby_dir.as_deref());
    let gem_lib_src = repo_root.join("gems/railwork/lib");
    let staging_dir = out_dir.join(".vfs-staging");

    println!("railwork: staging VFS at {}", staging_dir.display());
    let (app_n, std_n, gem_n) = prune::stage_vfs(
        &app_dir,
        stdlib_dir.as_deref(),
        &gem_lib_src,
        gems,
        &staging_dir,
    )?;
    println!("  app={} files, stdlib={} .rb files, gems={} files", app_n, std_n, gem_n);

    let raw_wasm = if skip_cargo {
        let profile = if debug { "debug" } else { "release" };
        repo_root
            .join("target/wasm32-wasip1")
            .join(profile)
            .join("railwork_core.wasm")
    } else {
        pipeline::run_cargo_build(&repo_root, &staging_dir, libruby_dir.as_deref(), host_stubs, debug)?
    };

    let wasm_opt_bin = toolchain::wasm_opt(wasm_opt_arg)?;
    let asyncified_wasm = staging_dir.join("railwork_asyncified.wasm");
    println!("railwork: running wasm-opt --asyncify -Oz");
    pipeline::run_wasm_opt_asyncify(&wasm_opt_bin, &raw_wasm, &asyncified_wasm)?;

    let final_wasm = staging_dir.join("railwork_final.wasm");
    if skip_wizer {
        fs::copy(&asyncified_wasm, &final_wasm).map_err(|e| e.to_string())?;
    } else {
        let wizer_bin = toolchain::wizer(wizer_arg)?;
        println!("railwork: snapshotting with wizer --allow-wasi");
        pipeline::run_wizer(&wizer_bin, &asyncified_wasm, &final_wasm, !host_stubs, &staging_dir)?;
    }

    let final_size = fs::metadata(&final_wasm).map_err(|e| e.to_string())?.len();
    let mb = final_size as f64 / (1024.0 * 1024.0);
    println!("railwork: snapshot size = {:.2} MiB ({} bytes)", mb, final_size);
    if final_size >= pipeline::MAX_WASM_BYTES {
        return Err(format!(
            "final wasm ({:.2} MiB) exceeds 25 MiB production envelope",
            mb
        ));
    }

    let host_js = repo_root.join("packages/host-wintercg/dist/index.js");
    let app_name = app_dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("railwork-app");
    let d1 = load_d1_configs(&app_dir, db == Some("d1"), app_name)?;
    targets::emit_bundle(target, &out_dir, &final_wasm, Some(&host_js), app_name, &d1)?;
    println!("railwork: emitted {:?} bundle in {}", target, out_dir.display());
    Ok(())
}

fn load_d1_configs(app: &std::path::Path, forced: bool, name: &str) -> Result<Vec<D1Config>, String> {
    match fs::read_to_string(app.join("config/railwork.d1.json")) {
        Ok(raw) => targets::parse_d1_configs(&raw),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(load_d1_config(app, forced, name)?.into_iter().collect()),
        Err(e) => Err(e.to_string()),
    }
}

fn load_d1_config(
    app_dir: &std::path::Path,
    forced: bool,
    app_name: &str,
) -> Result<Option<D1Config>, String> {
    let config_path = app_dir.join("config/database.yml");
    let yaml = match fs::read_to_string(config_path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error.to_string()),
    };
    let mut in_d1 = false;
    let mut found = false;
    let mut binding = None;
    let mut database_name = None;
    let mut database_id = None;
    let mut database_fallback = None;

    for line in yaml.lines().chain(std::iter::once("__end__:")) {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if line.len() == line.trim_start().len() {
            if in_d1 {
                found = true;
                break;
            }
            binding = None;
            database_name = None;
            database_id = None;
            database_fallback = None;
        }
        let Some((key, value)) = trimmed.split_once(':') else { continue };
        let value = value.trim().trim_matches(|c| c == '"' || c == '\'').to_string();
        match key.trim() {
            "adapter" => in_d1 = matches!(value.as_str(), "railwork_d1" | "d1"),
            "binding" => binding = Some(value),
            "database_name" => database_name = Some(value),
            "database_id" => database_id = Some(value),
            "database" => database_fallback = Some(value),
            _ => {}
        }
    }

    if !found && !forced {
        return Ok(None);
    }
    let config = D1Config {
        binding: binding.unwrap_or_else(|| "DB".to_string()),
        database_name: database_name
            .or(database_fallback)
            .unwrap_or_else(|| app_name.to_string()),
        database_id: database_id
            .unwrap_or_else(|| "00000000-0000-0000-0000-000000000000".to_string()),
    };
    config.validate()?;
    Ok(Some(config))
}
