//! `railwork new` project scaffolding and `railwork dev` local runner.

use std::fs;
use std::path::Path;
use std::process::Command;

pub fn create_new_app(dir: &Path) -> Result<(), String> {
    if dir.exists() && fs::read_dir(dir).map(|mut d| d.next().is_some()).unwrap_or(false) {
        return Err(format!("destination {} is not empty", dir.display()));
    }
    fs::create_dir_all(dir.join("app/controllers")).map_err(|e| e.to_string())?;
    fs::create_dir_all(dir.join("config")).map_err(|e| e.to_string())?;

    let app_name = dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("railwork_app");

    fs::write(
        dir.join("Gemfile"),
        "source \"https://rubygems.org\"\n\ngem \"railwork\"\ngem \"rack\", \"~> 3.0\"\n",
    )
    .map_err(|e| e.to_string())?;

    fs::write(
        dir.join("config.ru"),
        format!(
            r#"# frozen_string_literal: true
require "json"

app = lambda do |env|
  case [env["REQUEST_METHOD"], env["PATH_INFO"]]
  when ["GET", "/"], ["GET", "/health"]
    body = JSON.generate({{ "app" => "{app_name}", "status" => "ok", "ruby" => RUBY_VERSION }})
    [200, {{ "content-type" => "application/json" }}, [body]]
  else
    [404, {{ "content-type" => "application/json" }}, ['{{"error":"not_found"}}']]
  end
end

run app
"#
        ),
    )
    .map_err(|e| e.to_string())?;

    Ok(())
}

pub fn run_dev_server(dist_dir: &Path, port: u16) -> Result<(), String> {
    let wrangler = if cfg!(windows) { "wrangler.cmd" } else { "wrangler" };
    let status = Command::new(wrangler)
        .current_dir(dist_dir)
        .args(["dev", "--port", &port.to_string()])
        .status()
        .map_err(|e| format!("failed to launch wrangler dev: {}", e))?;
    if !status.success() {
        return Err(format!("wrangler dev exited with {}", status));
    }
    Ok(())
}
