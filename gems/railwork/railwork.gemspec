# frozen_string_literal: true

Gem::Specification.new do |spec|
  spec.name = "railwork"
  spec.version = "0.1.0"
  spec.authors = ["Railwork Contributors"]
  spec.summary = "Statically linked CRuby runtime for V8 isolates (Cloudflare Workers, Vercel Edge)"
  spec.description = <<~DESC
    Railwork runs Rails/Rack applications as a single wasm32-wasip1 binary
    with CRuby statically linked, a zero-JSON binary ABI across the
    V8/Wasm boundary, an embedded read-only virtual filesystem, and
    Wizer-snapshotted cold starts. This gem provides the Rack 3 bridge
    invoked directly from the Rust core via rb_funcallv.
  DESC
  spec.homepage = "https://github.com/dragoshouse/railwork"
  spec.license = "MIT"
  spec.required_ruby_version = ">= 3.2"

  spec.files = Dir.chdir(File.expand_path(__dir__)) do
    `git ls-files -z`.split("\x0").reject { |f| f.match(%r{\A(?:test|spec|features)/}) }
  end
  spec.require_paths = ["lib"]

  spec.add_dependency "rack", "~> 3.0"
end
