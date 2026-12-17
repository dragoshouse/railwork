//! Rails 8 starter and local development runner.
use clap::ValueEnum;
use std::{fs, path::Path, process::Command};

#[derive(Clone, Copy, ValueEnum)]
pub enum Database { D1, Postgres, Mongo }

#[derive(Clone, Copy, ValueEnum)]
pub enum Frontend { Svelte }

pub fn create_new_app(dir: &Path, db: Database, frontend: Option<Frontend>) -> Result<(), String> {
    if dir.exists() && fs::read_dir(dir).map_err(|e| e.to_string())?.next().is_some() {
        return Err(format!("destination {} is not empty", dir.display()));
    }
    let (gem, entry, database, railtie) = match db {
        Database::D1 => ("railwork-d1", "railwork_d1", "production:\n  adapter: railwork_d1\n  binding: DB\n  database_name: railwork-app\n  database_id: 00000000-0000-0000-0000-000000000001\n", "require \"active_record/railtie\"\n"),
        Database::Postgres => ("railwork-pg", "railwork_pg", "production:\n  adapter: railwork_postgresql\n  url: <%= ENV.fetch(\"DATABASE_URL\") %>\n", "require \"active_record/railtie\"\n"),
        Database::Mongo => ("railwork-mongo", "railwork_mongo", "", ""),
    };
    let root = crate::pipeline::find_repo_root(&std::env::current_dir().map_err(|e| e.to_string())?);
    let source = |name: &str| {
        let local = root.join("gems").join(name);
        if local.join(format!("{name}.gemspec")).is_file() {
            format!("path: {:?}", local.to_string_lossy().replace('\\', "/"))
        } else {
            format!("{:?}", format!("= {}", env!("CARGO_PKG_VERSION").replace('-', ".")))
        }
    };
    let gemfile = format!("source \"https://rubygems.org\"\n\ngem \"rails\", \"~> 8.0.0\"\ngem \"railwork\", {}\ngem \"{gem}\", {}, require: \"{entry}\"\n", source("railwork"), source(gem));
    write(dir, "Gemfile", &gemfile)?;
    write(dir, "config.ru", "require \"/app/config/environment\"\nrun RailworkApp::Application\n")?;
    write(dir, "config/environment.rb", "require \"/app/config/application\"\nRailworkApp::Application.initialize!\n")?;
    write(dir, "config/application.rb", &format!(r#"require "rails"
require "action_controller/railtie"
{railtie}require "railwork"
require "{entry}"
Railwork.install_railtie!

module RailworkApp
  class Application < Rails::Application
    config.load_defaults 8.0
    config.api_only = true
    config.secret_key_base = ENV.fetch("SECRET_KEY_BASE")
    config.public_file_server.enabled = true
    config.eager_load = true
  end
end
"#))?;
    write(dir, "config/routes.rb", r#"Rails.application.routes.draw do
  get "/health", to: proc { [200, { "content-type" => "application/json" }, ['{"status":"ok"}']] }
end
"#)?;
    if !database.is_empty() { write(dir, "config/database.yml", database)?; }
    if matches!(db, Database::Mongo) {
        write(dir, "config/mongoid.yml", "production:\n  clients:\n    default:\n      uri: <%= ENV.fetch(\"MONGODB_URI\") %>\n")?;
    }
    write(dir, "wrangler.toml", "name = \"railwork-app\"\nmain = \"dist/worker.mjs\"\ncompatibility_date = \"2026-07-01\"\n")?;
    write(dir, ".gitignore", "/dist/\n/.bundle/\n/node_modules/\n/frontend/node_modules/\n.env\n.env.*\n!.env.example\n/config/master.key\n/config/credentials/*.key\n")?;
    write(dir, "AGENTS.md", "# Railwork application\n\n- Build with `railwork build`; develop with `railwork dev`.\n- Run `railwork doctor --json` before building. Commit Gemfile.lock.\n- Keep secrets in Worker bindings, never in the VFS.\n- No native DB gems (pg/sqlite3), Nokogiri, gRPC, Vips or Puma in Wasm.\n- Add only the adapter gems this app needs. MongoDB is experimental.\n- D1: replace the placeholder database UUID in config/database.yml before deploying.\n")?;
    if matches!(frontend, Some(Frontend::Svelte)) {
        write(dir, "frontend/package.json", r#"{"private":true,"type":"module","scripts":{"dev":"vite","build":"vite build"},"devDependencies":{"svelte":"^5.0.0","vite":"^6.0.0","@sveltejs/vite-plugin-svelte":"^5.0.0"}}
"#)?;
        write(dir, "frontend/vite.config.js", r#"import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
export default defineConfig({ base: '/ui/', plugins: [svelte()], build: { outDir: '../public/ui', emptyOutDir: true } });
"#)?;
        write(dir, "frontend/index.html", "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>Railwork</title><div id=\"app\"></div><script type=\"module\" src=\"/src/main.js\"></script></html>\n")?;
        write(dir, "frontend/src/main.js", "import { mount } from 'svelte';\nimport App from './App.svelte';\nmount(App, { target: document.getElementById('app') });\n")?;
        write(dir, "frontend/src/App.svelte", "<h1>Railwork + Svelte</h1>\n<p>Start with <a href=\"/health\">the app health endpoint</a>.</p>\n")?;
    }
    Ok(())
}

fn write(root: &Path, name: &str, content: &str) -> Result<(), String> {
    let path = root.join(name);
    if let Some(parent) = path.parent() { fs::create_dir_all(parent).map_err(|e| e.to_string())?; }
    fs::write(path, content).map_err(|e| e.to_string())
}

pub fn run_dev_server(dist_dir: &Path, port: u16) -> Result<(), String> {
    let wrangler = if cfg!(windows) { "wrangler.cmd" } else { "wrangler" };
    let status = Command::new(wrangler).current_dir(dist_dir)
        .args(["dev", "--port", &port.to_string()]).status()
        .map_err(|e| format!("failed to launch wrangler dev: {e}"))?;
    if status.success() { Ok(()) } else { Err(format!("wrangler dev exited with {status}")) }
}
